use super::super::tests::{
    auth_reply, authority, av_status, capabilities_for_codec, exit_reply, host_reply, member,
    parameters, state, FakeTransport, FakeVideoTransport,
};
use super::*;
fn notification() -> InviteNotification {
    InviteNotification::decode(
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::uint(4, 2),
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
#[test]
fn from_authenticated_reuses_only_matching_app_authority() {
    let state = state();
    let authority = authority();
    let app = PendingAppAuth::new(authority, [9; 32])
        .unwrap()
        .complete(&auth_reply(), authority)
        .unwrap();
    let invite = notification();
    let mismatched = AppAuthority {
        logout_epoch: 1,
        ..authority
    };
    assert!(NativeIncomingSession::from_authenticated(
        &state,
        mismatched,
        app.clone(),
        parameters(),
        &invite,
        "peer"
    )
    .is_err());
    let session = NativeIncomingSession::from_authenticated(
        &state,
        authority,
        app,
        parameters(),
        &invite,
        "peer",
    )
    .unwrap();
    assert_eq!(session.app_session().app_uin(), 17);
}

fn ack_reply() -> Vec<u8> {
    host_reply(&p::bytes(
        1,
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::uint(4, 99),
            p::bytes(5, b"ack-cursor"),
            p::bytes(
                6,
                &p::message(&[
                    p::uint(1, 1),
                    p::bytes(2, &member("own", 0, 3)),
                    p::bytes(2, &member("peer", 1, 1)),
                ])
                .unwrap(),
            ),
            p::bytes(7, &p::uint(14, 0)),
        ])
        .unwrap(),
    ))
}
fn wrapped_reply(command: u32, body: &[u8]) -> Vec<u8> {
    let frame = app_frame::TaskFrame {
        command,
        integers: BTreeMap::from([
            (4, 0),
            (7, 0),
            (8, 0),
            (21, 0),
            (22, 17),
            (23, 0),
            (25, 0),
            (26, 0),
        ]),
        strings: BTreeMap::new(),
        payload: p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 17), p::bytes(3, body)]).unwrap(),
    }
    .encode()
    .unwrap();
    host_reply(&p::message(&[p::uint(1, 0), p::bytes(2, &frame)]).unwrap())
}
fn join_reply(codec: u64, forged_openid: bool) -> Vec<u8> {
    let (engine, channel) = capabilities_for_codec(codec);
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
    let mut peer = member("peer", 1, 1);
    if forged_openid {
        let mut values = fields(&peer).unwrap();
        values.retain(|field| field.number != 1);
        peer = p::message(
            &values
                .into_iter()
                .map(|field| match field.value {
                    Value::Varint(value) => p::uint(field.number, value),
                    Value::Bytes(value) => p::bytes(field.number, &value),
                    _ => unreachable!(),
                })
                .chain([p::bytes(1, b"wrong")])
                .collect::<Vec<_>>(),
        )
        .unwrap();
    }
    let members = p::message(&[
        p::uint(1, 2),
        p::bytes(2, &member("own", 0, 1)),
        p::bytes(2, &peer),
    ])
    .unwrap();
    // This is actual callee JoinRsp: Strategy4, AV9, live11/cookies12,
    // MemList13. Caller JoinClientRsp uses different numbered boundaries.
    wrapped_reply(
        3361,
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::bytes(4, &strategy),
            p::bytes(6, b"opaque-one"),
            p::bytes(6, b"opaque-two"),
            p::uint(5, 0),
            p::bytes(6, &[]),
            p::uint(8, 2),
            p::bytes(9, &av_status(1, 1)),
            p::uint(11, 99),
            p::bytes(12, b"joined-cursor"),
            p::bytes(13, &members),
        ])
        .unwrap(),
    )
}
fn transport(replies: Vec<(CallHostRoute, Vec<u8>)>) -> FakeTransport {
    FakeTransport(std::cell::RefCell::new(replies.into()))
}
fn session(transport: &FakeTransport, state: &mut AccountState) -> NativeIncomingSession {
    NativeIncomingSession::authenticate(
        transport,
        state,
        authority(),
        1,
        [2; 32],
        parameters(),
        &notification(),
        "peer",
    )
    .unwrap()
}
fn tasks(number: u32) -> TaskIds {
    TaskIds {
        sdk: number,
        host: number + 1,
    }
}
struct Unsent<'a> {
    inner: &'a FakeTransport,
    route: CallHostRoute,
    attempts: std::cell::Cell<usize>,
}
impl PersonalTransport for Unsent<'_> {
    fn call_rpc(
        &self,
        state: &mut AccountState,
        route: CallHostRoute,
        request: &[u8],
    ) -> Result<Vec<u8>> {
        if route == self.route {
            self.attempts.set(self.attempts.get() + 1);
            return Err(CallRpcNotSubmitted.into());
        }
        self.inner.call_rpc(state, route, request)
    }
}
#[test]
fn known_unsent_callee_actions_keep_cancel_phase_but_are_never_retried() {
    for operation in 0..3 {
        let transport = transport(if operation == 0 {
            vec![(CallHostRoute::AppAuth, auth_reply())]
        } else {
            vec![
                (CallHostRoute::AppAuth, auth_reply()),
                (CallHostRoute::RingingAck, ack_reply()),
            ]
        });
        let mut state = state();
        let mut session = session(&transport, &mut state);
        if operation != 0 {
            session
                .ringing_ack(&transport, &mut state, authority(), tasks(1))
                .unwrap();
        }
        let unsent = Unsent {
            inner: &transport,
            route: if operation == 0 {
                CallHostRoute::RingingAck
            } else {
                CallHostRoute::Transfer
            },
            attempts: std::cell::Cell::new(0),
        };
        for task in [2, 3] {
            let result = match operation {
                0 => session.ringing_ack(&unsent, &mut state, authority(), tasks(task)),
                1 => session.accept(&unsent, &mut state, authority(), tasks(task)),
                _ => session.reject(&unsent, &mut state, authority(), tasks(task)),
            };
            assert!(result.is_err());
            if task == 2 {
                assert!(result.unwrap_err().is::<CallRpcNotSubmitted>());
            }
        }
        assert_eq!(unsent.attempts.get(), 1);
        assert_eq!(
            session.phase(),
            if operation == 0 {
                IncomingPhase::Invited
            } else {
                IncomingPhase::Acknowledged
            }
        );
        let cancel = CancelNotification::decode(
            &p::message(&[p::uint(1, 7), p::uint(2, 9), p::uint(3, 0)]).unwrap(),
        )
        .unwrap();
        assert!(session.retire_cancel(&state, authority(), &cancel).unwrap());
        assert_eq!(session.phase(), IncomingPhase::Finished);
        assert!(transport.0.borrow().is_empty());
    }
}
#[test]
fn incoming_reject_uses_its_own_operation_and_cannot_be_replayed() {
    let reply = wrapped_reply(
        3095,
        &p::message(&[p::uint(1, 7), p::uint(2, 9), p::bytes(3, &[])]).unwrap(),
    );
    let transport = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (CallHostRoute::Transfer, reply),
    ]);
    let mut state = state();
    let mut session = session(&transport, &mut state);
    assert!(session
        .reject(&transport, &mut state, authority(), tasks(1))
        .is_err());
    session
        .ringing_ack(&transport, &mut state, authority(), tasks(1))
        .unwrap();
    session
        .reject(&transport, &mut state, authority(), tasks(2))
        .unwrap();
    assert_eq!(session.phase(), IncomingPhase::Finished);
    assert!(session
        .reject(&transport, &mut state, authority(), tasks(3))
        .is_err());
    assert!(transport.0.borrow().is_empty());
}
#[test]
fn unsent_ring_timeout_exit_keeps_the_cancel_phase_and_is_not_retried() {
    let transport = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
    ]);
    let mut state = state();
    let mut session = session(&transport, &mut state);
    session
        .ringing_ack(&transport, &mut state, authority(), tasks(1))
        .unwrap();
    let unsent = Unsent {
        inner: &transport,
        route: CallHostRoute::Transfer,
        attempts: std::cell::Cell::new(0),
    };
    let first = session.accept_timeout(&unsent, &mut state, authority(), tasks(2));
    assert!(first.unwrap_err().is::<CallRpcNotSubmitted>());
    assert!(session
        .accept_timeout(&unsent, &mut state, authority(), tasks(3))
        .is_err());
    assert_eq!(unsent.attempts.get(), 1);
    assert_eq!(session.phase(), IncomingPhase::Acknowledged);
}
#[test]
fn incoming_known_unselected_media_keeps_joined_control_for_one_exit() {
    let transport = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (CallHostRoute::Transfer, join_reply(0, false)),
        (CallHostRoute::Transfer, exit_reply()),
    ]);
    let mut state = state();
    let mut session = session(&transport, &mut state);
    session
        .ringing_ack(&transport, &mut state, authority(), tasks(1))
        .unwrap();
    assert!(session
        .accept(&transport, &mut state, authority(), tasks(2))
        .unwrap_err()
        .is::<UnsupportedCallMedia>());
    assert_eq!(session.phase(), IncomingPhase::Joined);
    assert!(session.take_media(&state, authority(), 0, 0).is_err());
    session
        .exit(&transport, &mut state, authority(), tasks(3), false)
        .unwrap();
    assert!(transport.0.borrow().is_empty());
}
#[test]
fn incoming_participant_mismatch_is_uncertain_and_cannot_be_canceled_as_caller() {
    let transport = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (CallHostRoute::Transfer, join_reply(17, true)),
    ]);
    let mut state = state();
    let mut session = session(&transport, &mut state);
    session
        .ringing_ack(&transport, &mut state, authority(), tasks(1))
        .unwrap();
    assert!(session
        .accept(&transport, &mut state, authority(), tasks(2))
        .is_err());
    assert_eq!(session.phase(), IncomingPhase::Uncertain);
    assert!(session
        .exit(&transport, &mut state, authority(), tasks(3), false)
        .is_err());
    assert!(transport.0.borrow().is_empty());
}
#[test]
fn incoming_builders_have_source_selected_ack_and_reject_tags() {
    let parameters = parameters();
    let room = VoiceRoom {
        room: 7,
        room_key: 9,
        own_member: 0,
    };
    let request = personal::acknowledge_voice(&parameters.inputs(), room, 1).unwrap();
    assert_eq!(request.operation, personal::HostOperation::RingingAck);
    let wrapper = fields(request.body()).unwrap();
    assert_eq!(
        wrapper.iter().map(|field| field.number).collect::<Vec<_>>(),
        vec![1, 3]
    );
    let ack = fields(data(&wrapper, 1).unwrap()).unwrap();
    assert_eq!(
        ack.iter().map(|field| field.number).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6, 7, 9, 11, 12, 13, 14, 15]
    );
    assert_eq!(number(&ack, 4, None).unwrap(), 1);
    assert_eq!(number(&ack, 13, None).unwrap(), 1);
    let reject = personal::reject(&parameters.inputs(), room, 2).unwrap();
    assert_eq!(reject.command_id, Some(3095));
    let body = fields(reject.body.as_deref().unwrap()).unwrap();
    assert_eq!(
        body.iter().map(|field| field.number).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6]
    );
    assert_eq!(number(&body, 6, None).unwrap(), 1);
    let join = personal::join(&parameters.inputs(), room, 0, 3).unwrap();
    assert_eq!(
        number(&fields(join.body.as_deref().unwrap()).unwrap(), 8, None).unwrap(),
        0
    );
}

#[test]
fn acked_callee_polls_without_join_and_only_newer_full_roster_handles_elsewhere() {
    use super::super::tests::roster_sync;
    let transport = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (
            CallHostRoute::LiveSync,
            roster_sync(1, Some(1), Some(1), false),
        ),
        (
            CallHostRoute::LiveSync,
            roster_sync(2, Some(1), Some(1), true),
        ),
    ]);
    let mut state = state();
    let mut session = session(&transport, &mut state);
    session
        .ringing_ack(&transport, &mut state, authority(), tasks(1))
        .unwrap();
    assert_eq!(
        session
            .poll(&transport, &mut state, authority(), tasks(2))
            .unwrap(),
        SyncProgress::Waiting
    );
    assert_eq!(session.phase(), IncomingPhase::Acknowledged);
    assert_eq!(session.base.active.as_ref().unwrap().member_sequence, 1);
    assert_eq!(
        session
            .poll(&transport, &mut state, authority(), tasks(3))
            .unwrap(),
        SyncProgress::Terminal(RemoteTermination::LocalStop(
            LocalStopReason::HandledElsewhere { sdk_end: 13 }
        ))
    );
    assert_eq!(session.phase(), IncomingPhase::Finished);
    assert!(transport.0.borrow().is_empty());
    // A zero-sequence ACK may omit both the roster and caller member.
    // Bind once from the next authenticated roster, using the invitation's
    // expected app identity; a different identity must not establish it.
    for wrong_identity in [false, true] {
        let empty_ack = host_reply(&p::bytes(
            1,
            &p::message(&[
                p::uint(1, 7),
                p::uint(2, 9),
                p::uint(3, 0),
                p::uint(4, 99),
                p::bytes(5, b"ack-cursor"),
                p::bytes(6, &p::message(&[p::uint(1, 0), p::bytes(3, b"")]).unwrap()),
            ])
            .unwrap(),
        ));
        let wire = self::transport(vec![
            (CallHostRoute::AppAuth, auth_reply()),
            (CallHostRoute::RingingAck, empty_ack),
            (
                CallHostRoute::LiveSync,
                roster_sync(1, Some(3), Some(1), false),
            ),
        ]);
        let mut next_state = super::super::tests::state();
        let mut next = self::session(&wire, &mut next_state);
        next.invite.caller_member = None;
        if wrong_identity {
            next.invite.caller_openid = b"different-peer".to_vec();
        }
        next.ringing_ack(&wire, &mut next_state, authority(), tasks(1))
            .unwrap();
        assert!(!next
            .base
            .active
            .as_ref()
            .unwrap()
            .original_members
            .contains_key("peer"));
        let update = next.poll(&wire, &mut next_state, authority(), tasks(2));
        if wrong_identity {
            assert!(update.is_err());
            assert!(next.invite.caller_member.is_none());
        } else {
            assert_eq!(update.unwrap(), SyncProgress::Waiting);
            assert_eq!(next.invite.caller_member, Some(1));
            assert!(next
                .base
                .active
                .as_ref()
                .unwrap()
                .unbound_peer_openid
                .is_none());
        }
    }
}
#[test]
fn joined_callee_remote_hangup_requests_exit_even_after_peer_is_not_joined() {
    use super::super::tests::{recorded_exit_reason, roster_sync, RecordingTransport};
    let endpoint = p::message(&[p::bytes(1, b"192.0.2.1"), p::uint(2, 24000)]).unwrap();
    let connection = p::message(&[
        p::uint(1, 3),
        p::bytes(2, b"fixture"),
        p::uint(3, 1),
        p::bytes(4, &endpoint),
        p::bytes(5, &endpoint),
    ])
    .unwrap();
    let relay = p::message(&[p::bytes(1, &connection), p::bytes(2, &endpoint)]).unwrap();
    let item = |kind, body: &[u8]| p::message(&[p::uint(1, kind), p::bytes(2, body)]).unwrap();
    let notify = p::message(&[
        p::uint(3, 7),
        p::uint(4, 9),
        p::bytes(5, &item(17, &relay)),
        p::bytes(5, &item(12, &av_status(3, 0))),
    ])
    .unwrap();
    let message = p::message(&[p::uint(1, 10002), p::bytes(2, &notify)]).unwrap();
    let relay_update = host_reply(
        &p::message(&[p::bytes(1, &item(1, &message)), p::bytes(2, b"updated")]).unwrap(),
    );
    let transport = RecordingTransport {
        inner: transport(vec![
            (CallHostRoute::AppAuth, auth_reply()),
            (CallHostRoute::RingingAck, ack_reply()),
            (CallHostRoute::Transfer, join_reply(17, false)),
            (
                CallHostRoute::LiveSync,
                roster_sync(3, Some(1), Some(2), false),
            ),
            (
                CallHostRoute::LiveSync,
                roster_sync(4, Some(1), Some(3), false),
            ),
            (
                CallHostRoute::LiveSync,
                roster_sync(5, Some(1), Some(1), false),
            ),
            (CallHostRoute::LiveSync, relay_update),
            (
                CallHostRoute::LiveSync,
                roster_sync(6, Some(1), Some(4), false),
            ),
            (CallHostRoute::Transfer, exit_reply()),
        ]),
        requests: Default::default(),
    };
    let mut state = state();
    let mut session = NativeIncomingSession::authenticate(
        &transport,
        &mut state,
        authority(),
        1,
        [2; 32],
        parameters(),
        &notification(),
        "peer",
    )
    .unwrap();
    session
        .ringing_ack(&transport, &mut state, authority(), tasks(1))
        .unwrap();
    assert_eq!(
        number(&fields(&session.base.parameters.group).unwrap(), 7, None).unwrap(),
        1
    );
    session
        .accept(&transport, &mut state, authority(), tasks(2))
        .unwrap();
    assert_eq!(
        number(&fields(&session.base.parameters.group).unwrap(), 7, None).unwrap(),
        1
    );
    for task in [3, 4] {
        assert_eq!(
            session
                .poll(&transport, &mut state, authority(), tasks(task))
                .unwrap(),
            SyncProgress::Waiting
        );
        assert_eq!(session.phase(), IncomingPhase::Joined);
        assert_eq!(session.base.phase(), PersonalPhase::Joined);
        assert!(!session.media_ready(&state, authority()).unwrap());
    }
    assert_eq!(
        session
            .poll(&transport, &mut state, authority(), tasks(5))
            .unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(session.phase(), IncomingPhase::Joined);
    session.take_media(&state, authority(), 0, 0).unwrap();
    let original_strategy = session.base.active.as_ref().unwrap().strategy.clone();
    assert_eq!(
        session
            .poll(&transport, &mut state, authority(), tasks(6))
            .unwrap(),
        SyncProgress::MediaReady
    );
    assert_eq!(session.peer_microphone_muted(), Some(true));
    let active = session.base.active.as_ref().unwrap();
    assert_eq!(*active.strategy, *original_strategy);
    assert_eq!(active.cookies, b"updated");
    assert!(active.media_taken);
    assert!(matches!(
        session
            .poll(&transport, &mut state, authority(), tasks(7))
            .unwrap(),
        SyncProgress::Terminal(RemoteTermination::Exit(RemoteExitReason::LastPeerLeft))
    ));
    session
        .finish_remote(&transport, &mut state, authority(), tasks(8), false)
        .unwrap();
    assert_eq!(session.phase(), IncomingPhase::Finished);
    assert_eq!(
        recorded_exit_reason(&transport.requests.borrow().last().unwrap().1),
        5
    );
}

#[test]
fn ringing_relay_target_is_optional_and_scoped_to_acknowledged_phase() {
    let endpoint = p::message(&[p::bytes(1, b"127.0.0.1"), p::uint(2, 6000)]).unwrap();
    let ack_with_relay = host_reply(&p::bytes(
        1,
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::uint(4, 99),
            p::bytes(5, b"ack-cursor"),
            p::bytes(
                6,
                &p::message(&[
                    p::uint(1, 1),
                    p::bytes(2, &member("own", 0, 3)),
                    p::bytes(2, &member("peer", 1, 1)),
                ])
                .unwrap(),
            ),
            p::bytes(
                7,
                &p::message(&[
                    p::uint(14, 0),
                    p::bytes(
                        15,
                        &p::message(&[p::uint(1, 1), p::bytes(4, &endpoint)]).unwrap(),
                    ),
                ])
                .unwrap(),
            ),
        ])
        .unwrap(),
    ));

    // 1. ACK without relay addresses yields empty candidates and Ok(None).
    let wire_empty = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
    ]);
    let mut st = state();
    let mut s = session(&wire_empty, &mut st);
    assert!(s.ringing_relay_candidates().is_err());
    s.ringing_ack(&wire_empty, &mut st, authority(), tasks(1))
        .unwrap();
    assert!(s.ringing_relay_candidates().unwrap().is_empty());
    assert!(s
        .ringing_relay_target(&st, authority(), 0, 0)
        .unwrap()
        .is_none());

    // 2. ACK carrying field 15 relay addresses (without media key) returns target while Acknowledged.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_with_relay),
        (CallHostRoute::Transfer, join_reply(17, false)),
    ]);
    let mut st = state();
    let mut s = session(&wire, &mut st);
    s.ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    let candidates = s.ringing_relay_candidates().unwrap();
    assert_eq!(candidates.len(), 1);
    let target = s
        .ringing_relay_target(&st, authority(), 0, 0)
        .unwrap()
        .expect("ringing target");
    assert_eq!(target.endpoint, "127.0.0.1:6000".parse().unwrap());
    assert_eq!(target.connection_id, 1);

    // 3. Once Joined, ringing_relay_target is no longer available.
    s.accept(&wire, &mut st, authority(), tasks(2)).unwrap();
    assert!(s.ringing_relay_target(&st, authority(), 0, 0).is_err());
}

#[test]
#[expect(clippy::too_many_lines)]
fn incoming_video_and_voice_accept_peer_channel_lite_access_flag() {
    let video_invite = InviteNotification::decode(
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
    .unwrap();
    assert_eq!(video_invite.room_type, Some(1));

    let join_with_channel = |video: bool, channel_flags: u64| {
        let engine = if video {
            p::message(&[
                p::uint(5, 17),
                p::uint(6, 0x106),
                p::uint(7, 0x482_0000),
                p::uint(33, 0x8808_0800),
                p::uint(40, 7),
            ])
            .unwrap()
        } else {
            p::message(&[p::uint(5, 17), p::uint(6, 0x106), p::uint(7, 0x480_0000)]).unwrap()
        };
        let channel = p::message(&[p::uint(1, channel_flags), p::uint(2, 3)]).unwrap();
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
        let av = if video {
            av_status(3, 3)
        } else {
            av_status(1, 1)
        };
        wrapped_reply(
            3361,
            &p::message(&[
                p::uint(1, 7),
                p::uint(2, 9),
                p::uint(3, 0),
                p::bytes(4, &strategy),
                p::bytes(6, b"opaque-one"),
                p::bytes(6, b"opaque-two"),
                p::uint(5, 0),
                p::bytes(6, &[]),
                p::uint(8, if video { 1 } else { 2 }),
                p::bytes(9, &av),
                p::uint(11, 99),
                p::bytes(12, b"joined-cursor"),
                p::bytes(13, &members),
            ])
            .unwrap(),
        )
    };

    // Incoming video call with caller channel flags = 3 (relay + lite-access bit) succeeds.
    let wire = FakeVideoTransport(std::cell::RefCell::new(
        vec![
            (CallHostRoute::AppAuth, auth_reply()),
            (CallHostRoute::RingingAck, ack_reply()),
            (CallHostRoute::Transfer, join_with_channel(true, 3)),
        ]
        .into(),
    ));
    let mut st = state();
    let mut video_params = parameters();
    video_params.apply_offer(
        &wechat_protocol::calls::voice_offer::VoiceOffer::from_owned_random_video(
            0x0102_0300,
            [9; 32],
            Default::default(),
        )
        .unwrap(),
    );
    let mut s = NativeIncomingSession::authenticate(
        &wire,
        &mut st,
        authority(),
        1,
        [9; 32],
        video_params,
        &video_invite,
        "peer",
    )
    .unwrap();
    s.ringing_ack(&wire, &mut st, authority(), tasks(1))
        .unwrap();
    s.accept_with_camera(&wire, &mut st, authority(), true, tasks(2))
        .unwrap();
    assert_eq!(s.phase(), IncomingPhase::Joined);
    let media = s.take_media(&st, authority(), 0, 0).unwrap();
    assert_eq!(media.video_dec_cap_mask, 0x8808_0800);
    assert_eq!(media.video_rotate_param, None);

    // Incoming voice call with caller channel flags = 3 and extended audio cap 0x4800000 succeeds.
    let voice_wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, ack_reply()),
        (CallHostRoute::Transfer, join_with_channel(false, 3)),
    ]);
    let mut voice_st = state();
    let mut voice_s = session(&voice_wire, &mut voice_st);
    voice_s
        .ringing_ack(&voice_wire, &mut voice_st, authority(), tasks(1))
        .unwrap();
    voice_s
        .accept(&voice_wire, &mut voice_st, authority(), tasks(2))
        .unwrap();
    assert_eq!(voice_s.phase(), IncomingPhase::Joined);
    assert!(voice_s.take_media(&voice_st, authority(), 0, 0).is_ok());

    // Unknown channel flag bits (e.g. 6) remain rejected with UnsupportedCallMedia.
    let bad_wire = FakeVideoTransport(std::cell::RefCell::new(
        vec![
            (CallHostRoute::AppAuth, auth_reply()),
            (CallHostRoute::RingingAck, ack_reply()),
            (CallHostRoute::Transfer, join_with_channel(true, 6)),
        ]
        .into(),
    ));
    let mut bad_st = state();
    let mut bad_params = parameters();
    bad_params.apply_offer(
        &wechat_protocol::calls::voice_offer::VoiceOffer::from_owned_random_video(
            0x0102_0300,
            [9; 32],
            Default::default(),
        )
        .unwrap(),
    );
    let mut bad_s = NativeIncomingSession::authenticate(
        &bad_wire,
        &mut bad_st,
        authority(),
        1,
        [9; 32],
        bad_params,
        &video_invite,
        "peer",
    )
    .unwrap();
    bad_s
        .ringing_ack(&bad_wire, &mut bad_st, authority(), tasks(1))
        .unwrap();
    assert!(bad_s
        .accept_with_camera(&bad_wire, &mut bad_st, authority(), true, tasks(2))
        .unwrap_err()
        .is::<UnsupportedCallMedia>());
}

#[test]
fn incoming_video_take_media_propagates_rotate_param() {
    let video_invite = InviteNotification::decode(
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
        let join = wrapped_reply(
            3361,
            &p::message(&[
                p::uint(1, 7),
                p::uint(2, 9),
                p::uint(3, 0),
                p::bytes(4, &strategy),
                p::uint(5, 0),
                p::uint(8, 1),
                p::bytes(9, &av_status(3, 3)),
                p::uint(11, 99),
                p::bytes(12, b"joined-cursor"),
                p::bytes(13, &members),
            ])
            .unwrap(),
        );
        let wire = FakeVideoTransport(std::cell::RefCell::new(
            vec![
                (CallHostRoute::AppAuth, auth_reply()),
                (CallHostRoute::RingingAck, ack_reply()),
                (CallHostRoute::Transfer, join),
            ]
            .into(),
        ));
        let mut st = state();
        let mut video_params = parameters();
        video_params.apply_offer(
            &wechat_protocol::calls::voice_offer::VoiceOffer::from_owned_random_video(
                0x0102_0300,
                [9; 32],
                Default::default(),
            )
            .unwrap(),
        );
        let mut s = NativeIncomingSession::authenticate(
            &wire,
            &mut st,
            authority(),
            1,
            [9; 32],
            video_params,
            &video_invite,
            "peer",
        )
        .unwrap();
        s.ringing_ack(&wire, &mut st, authority(), tasks(1))
            .unwrap();
        s.accept_with_camera(&wire, &mut st, authority(), true, tasks(2))
            .unwrap();
        let media = s.take_media(&st, authority(), 0, 0).unwrap();
        assert_eq!(media.video_rotate_param, rotate_param.map(|v| v as u32));
        assert_eq!(
            DirectVideoTxOrientation::from_rotate_param(media.video_rotate_param),
            expected
        );
    }
}

mod av_order_tests;
mod muted_join_tests;
