use super::*;

#[test]
fn direct_member_accepts_one_opaque_extension_and_still_checks_identity() {
    // Hand-encoded member matching the wire shape observed on outgoing direct
    // video answers: fields 1 (openid), 2 (member_id=1), 3 (status=1),
    // 7 (username), and 10 (opaque length-delimited extension).
    const RAW_MEMBER_WITH_FIELD10: &[u8] = &[
        0x0a, 0x04, b'p', b'e', b'e', b'r', 0x10, 0x01, 0x18, 0x01, 0x3a, 0x04, b'p', b'e', b'e',
        b'r', 0x52, 0x03, 0x08, 0x01, 0xff,
    ];
    let parsed = parse_roster_entries(vec![RAW_MEMBER_WITH_FIELD10], "own", "peer").unwrap();
    assert_eq!(parsed["peer"].member, 1);
    assert_eq!(parsed["peer"].status, 1);
    assert_eq!(parsed["peer"].openid, b"peer");
    assert!(parse_roster_entries(vec![RAW_MEMBER_WITH_FIELD10], "own", "other").is_err());

    let mut empty_ext = member("peer", 2, 3);
    empty_ext.extend(p::bytes(10, &[]));
    assert_eq!(
        parse_roster_entries(vec![&empty_ext], "own", "peer").unwrap()["peer"].member,
        2
    );

    let mut dup = RAW_MEMBER_WITH_FIELD10.to_vec();
    dup.extend(p::bytes(10, &[1]));
    assert!(parse_roster_entries(vec![&dup], "own", "peer").is_err());
    for bad in [
        p::uint(10, 1),
        vec![0x55, 0, 0, 0, 0],
        vec![0x51, 0, 0, 0, 0, 0, 0, 0, 0],
        p::bytes(11, b"unknown"),
    ] {
        let mut invalid = member("peer", 2, 3);
        invalid.extend(bad);
        assert!(parse_roster_entries(vec![&invalid], "own", "peer").is_err());
    }
    let own_same_id = member("own", 1, 1);
    assert!(
        parse_roster_entries(vec![&own_same_id, RAW_MEMBER_WITH_FIELD10], "own", "peer").is_err()
    );
}

#[test]
fn av_member_accepts_scalar_or_opaque_field_four_without_weakening_other_checks() {
    // Hand-encoded AV snapshot matching the wire shape observed on outgoing
    // direct video answers: field 3 (seq=2), member 0 (proto3 zero omitted)
    // with scalar field 4, and member 1 with length-delimited opaque field 4.
    const RAW_AV_MIXED_FIELD4: &[u8] = &[
        0x18, 0x02, 0x22, 0x04, 0x10, 0x03, 0x20, 0x01, 0x22, 0x09, 0x08, 0x01, 0x10, 0x03, 0x22,
        0x03, 0x08, 0x01, 0xff,
    ];
    let (seq, mixed) = av(RAW_AV_MIXED_FIELD4, 0, 1).unwrap();
    assert_eq!(seq, 2);
    assert_eq!(mixed.get(&0), Some(&(3, None)));
    assert_eq!(mixed.get(&1), Some(&(3, None)));
    assert!(av(RAW_AV_MIXED_FIELD4, 0, 2).is_err());

    let parse = |extra: Vec<Vec<u8>>| {
        let mut entry = vec![p::uint(1, 2), p::uint(2, 3)];
        entry.extend(extra);
        let raw = p::message(&[p::bytes(4, &p::message(&entry).unwrap())]).unwrap();
        av(&raw, 1, 2)
    };
    let (_, baseline) = parse(vec![]).unwrap();
    for field in [
        p::uint(4, 0),
        p::uint(4, u64::from(u32::MAX)),
        p::bytes(4, &[]),
        p::bytes(4, &[0xff, 0]),
    ] {
        assert_eq!(parse(vec![field]).unwrap().1, baseline);
    }
    for bad in [
        vec![p::bytes(4, &[]), p::uint(4, 1)],
        vec![p::bytes(4, &[]), p::bytes(4, &[1])],
        vec![p::uint(4, 1), p::uint(4, 2)],
        vec![p::uint(4, u64::from(u32::MAX) + 1)],
        vec![vec![0x25, 0, 0, 0, 0]],
        vec![vec![0x21, 0, 0, 0, 0, 0, 0, 0, 0]],
        vec![p::bytes(5, &[])],
        vec![p::bytes(4, &[1]), p::uint(6, 1)],
    ] {
        assert!(parse(bad).is_err());
    }
}

fn start_video_caller(
    syncs: Vec<Vec<u8>>,
) -> (FakeVideoTransport, AccountState, NativePersonalSession) {
    let mut queue = std::collections::VecDeque::from([
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::Invite, invite_reply()),
    ]);
    for reply in syncs {
        queue.push_back((CallHostRoute::LiveSync, reply));
    }
    let transport = FakeVideoTransport(std::cell::RefCell::new(queue));
    let mut account = state();
    let mut session = NativePersonalSession::authenticate(
        &transport,
        &mut account,
        authority(),
        1,
        [9; 32],
        parameters(),
    )
    .unwrap();
    session
        .invite_with_mode(
            &transport,
            &mut account,
            authority(),
            "peer",
            personal::CallMediaMode::Video {
                camera_enabled: true,
            },
            123,
            TaskIds { sdk: 1, host: 2 },
        )
        .unwrap();
    (transport, account, session)
}

#[test]
fn outgoing_video_answer_with_opaque_member_and_av_extensions_attaches_media_and_checks_room() {
    let mut peer_joined = member("peer", 1, 1);
    peer_joined.extend(p::bytes(10, &[0x08, 0x01, 0xff]));
    let roster_update = |room: u64, peer_entry: &[u8]| {
        p::message(&[
            p::uint(1, room),
            p::uint(2, 9),
            p::uint(3, 2),
            p::bytes(4, &member("own", 0, 1)),
            p::bytes(4, peer_entry),
        ])
        .unwrap()
    };
    let av_update = |seq: u32, peer_status: u64| {
        p::message(&[
            p::uint(3, u64::from(seq)),
            p::bytes(
                4,
                &p::message(&[p::uint(1, 0), p::uint(2, 3), p::uint(4, 1)]).unwrap(),
            ),
            p::bytes(
                4,
                &p::message(&[
                    p::uint(1, 1),
                    p::uint(2, peer_status),
                    p::bytes(4, &[0xff, 0]),
                ])
                .unwrap(),
            ),
        ])
        .unwrap()
    };
    let sync_reply = |notify_room: u64, roster: Option<&[u8]>, av_bytes: &[u8], cursor: &[u8]| {
        let mut notify = vec![p::uint(3, notify_room), p::uint(4, 9)];
        if let Some(roster) = roster {
            notify.push(p::bytes(
                5,
                &p::message(&[p::uint(1, 10), p::bytes(2, roster)]).unwrap(),
            ));
        }
        notify.push(p::bytes(
            5,
            &p::message(&[p::uint(1, 12), p::bytes(2, av_bytes)]).unwrap(),
        ));
        let cmd = p::message(&[
            p::uint(1, 10002),
            p::bytes(2, &p::message(&notify).unwrap()),
        ])
        .unwrap();
        let item = p::message(&[p::uint(1, 1), p::bytes(2, &cmd)]).unwrap();
        host_reply(&p::message(&[p::bytes(1, &item), p::bytes(2, cursor)]).unwrap())
    };

    let answer = sync_reply(
        7,
        Some(&roster_update(7, &peer_joined)),
        &av_update(2, 3),
        b"vid-joined",
    );
    let cam_off = sync_reply(7, None, &av_update(3, 1), b"vid-cam-off");
    let (transport, mut account, mut session) = start_video_caller(vec![answer, cam_off]);
    assert_eq!(session.phase(), PersonalPhase::Ringing);
    assert_eq!(
        session
            .poll(
                &transport,
                &mut account,
                authority(),
                TaskIds { sdk: 2, host: 3 }
            )
            .unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(session.phase(), PersonalPhase::Joined);
    assert_eq!(session.peer_microphone_muted(), Some(false));
    assert_eq!(session.peer_camera_enabled(), Some(true));
    let media = session.take_media(&account, authority(), 0, 0).unwrap();
    assert!(media.video_enabled);
    assert_eq!(media.peer_member, 1);
    assert_eq!(
        session
            .poll(
                &transport,
                &mut account,
                authority(),
                TaskIds { sdk: 3, host: 4 }
            )
            .unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(session.peer_microphone_muted(), Some(false));
    assert_eq!(session.peer_camera_enabled(), Some(false));

    let swapped_openid = p::message(&[
        p::bytes(1, b"wrong-openid"),
        p::uint(2, 1),
        p::uint(3, 1),
        p::bytes(7, b"peer"),
        p::bytes(10, &[0x08, 0x01]),
    ])
    .unwrap();
    let initial_av = av_update(2, 3);
    for bad_sync in [
        sync_reply(8, Some(&roster_update(7, &peer_joined)), &initial_av, b"x"),
        sync_reply(7, Some(&roster_update(8, &peer_joined)), &initial_av, b"x"),
        sync_reply(
            7,
            Some(&roster_update(7, &swapped_openid)),
            &initial_av,
            b"x",
        ),
    ] {
        let (transport, mut account, mut session) = start_video_caller(vec![bad_sync]);
        assert!(session
            .poll(
                &transport,
                &mut account,
                authority(),
                TaskIds { sdk: 2, host: 3 }
            )
            .is_err());
        assert_eq!(session.phase(), PersonalPhase::Uncertain);
        assert_eq!(session.active.as_ref().unwrap().cookies, b"old");
        assert!(session.take_media(&account, authority(), 0, 0).is_err());
    }
}

#[test]
fn video_av_snapshot_accepts_room_key_and_video_type_fields_and_init_vcap() {
    let raw_av = p::message(&[
        p::uint(1, 0),
        p::uint(1, 1),
        p::uint(2, 0),
        p::uint(2, 1),
        p::uint(3, 2),
        p::bytes(
            4,
            &p::message(&[p::uint(1, 0), p::uint(2, 3), p::uint(4, 1)]).unwrap(),
        ),
        p::bytes(4, &p::message(&[p::uint(1, 1), p::uint(2, 3)]).unwrap()),
    ])
    .unwrap();
    let (seq, parsed) = av(&raw_av, 0, 1).unwrap();
    assert_eq!(seq, 2);
    assert_eq!(parsed.get(&0).map(|(s, _)| *s), Some(3));
    assert_eq!(parsed.get(&1).map(|(s, _)| *s), Some(3));

    for channel_flags in [2, 3] {
        let engine = p::message(&[
            p::uint(5, 17),
            p::uint(6, 0x106),
            p::uint(7, 0x482_0000),
            p::uint(33, 0x8808_0800),
            p::bytes(41, &[8, 1]),
        ])
        .unwrap();
        let channel = p::message(&[p::uint(1, channel_flags), p::uint(2, 3)]).unwrap();
        assert!(profile_for_mode(&engine, &channel, true).is_ok());

        let voice_engine =
            p::message(&[p::uint(5, 17), p::uint(6, 0x106), p::uint(7, 0x480_0000)]).unwrap();
        assert!(profile_for_mode(&voice_engine, &channel, false).is_ok());
    }
    for bad_flags in [0, 1, 4, 6] {
        let engine =
            p::message(&[p::uint(5, 17), p::uint(6, 0x106), p::uint(7, 0x482_0000)]).unwrap();
        let channel = p::message(&[p::uint(1, bad_flags), p::uint(2, 3)]).unwrap();
        assert!(profile_for_mode(&engine, &channel, true)
            .unwrap_err()
            .is::<UnsupportedCallMedia>());
    }
}

#[test]
fn caller_take_media_propagates_rotate_param_for_desktop_phone_and_unknown_peers() {
    let roster_joined = p::message(&[
        p::uint(1, 7),
        p::uint(2, 9),
        p::uint(3, 2),
        p::bytes(4, &member("own", 0, 1)),
        p::bytes(4, &member("peer", 1, 1)),
    ])
    .unwrap();
    let av_video = p::message(&[
        p::uint(3, 2),
        p::bytes(4, &p::message(&[p::uint(1, 0), p::uint(2, 3)]).unwrap()),
        p::bytes(4, &p::message(&[p::uint(1, 1), p::uint(2, 3)]).unwrap()),
    ])
    .unwrap();

    for (rotate_param, expected) in [
        (Some(1u64), DirectVideoTxOrientation::Upright),
        (Some(0u64), DirectVideoTxOrientation::Rotated90Ccw),
        (None, DirectVideoTxOrientation::Rotated90Ccw),
        (Some(2u64), DirectVideoTxOrientation::Rotated90Ccw),
    ] {
        let mut ef = vec![
            p::uint(2, 0x3fdf),
            p::uint(5, 17),
            p::uint(6, 0x106),
            p::uint(7, 0x482_0000),
            p::uint(33, 0xaa00_0a00),
        ];
        if let Some(rp) = rotate_param {
            ef.push(p::uint(36, rp));
        }
        let engine = p::message(&ef).unwrap();
        let channel = p::message(&[p::uint(1, 3), p::uint(2, 3)]).unwrap();
        let cap_msg = p::message(&[
            p::uint(1, 2),
            p::bytes(
                2,
                &p::message(&[p::bytes(1, &engine), p::bytes(2, &channel)]).unwrap(),
            ),
        ])
        .unwrap();
        let notify = p::message(&[
            p::uint(3, 7),
            p::uint(4, 9),
            p::bytes(
                5,
                &p::message(&[p::uint(1, 10), p::bytes(2, &roster_joined)]).unwrap(),
            ),
            p::bytes(
                5,
                &p::message(&[p::uint(1, 11), p::bytes(2, &cap_msg)]).unwrap(),
            ),
            p::bytes(
                5,
                &p::message(&[p::uint(1, 12), p::bytes(2, &av_video)]).unwrap(),
            ),
        ])
        .unwrap();
        let cmd = p::message(&[p::uint(1, 10002), p::bytes(2, &notify)]).unwrap();
        let item = p::message(&[p::uint(1, 1), p::bytes(2, &cmd)]).unwrap();
        let sync = host_reply(&p::message(&[p::bytes(1, &item), p::bytes(2, b"c2")]).unwrap());

        let (transport, mut account, mut session) = start_video_caller(vec![sync]);
        assert_eq!(
            session
                .poll(
                    &transport,
                    &mut account,
                    authority(),
                    TaskIds { sdk: 2, host: 3 },
                )
                .unwrap(),
            SyncProgress::MediaReady
        );
        let media = session.take_media(&account, authority(), 0, 0).unwrap();
        assert_eq!(media.video_rotate_param, rotate_param.map(|v| v as u32));
        assert_eq!(
            DirectVideoTxOrientation::from_rotate_param(media.video_rotate_param),
            expected
        );
    }
}
