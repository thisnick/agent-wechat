//! Ordering tests for ringing incoming `LiveSync` AV snapshots (`kind = 12`)
//! arriving before a roster (`kind = 10`) binds the caller's numeric member ID.
use super::*;

/// Hand-assembled protobuf wire bytes for a direct-call AV snapshot (`kind = 12`),
/// constructed directly from the wire schema without our own encoder:
/// - field 3 (`sequence`): `1` (`0x18 0x01`)
/// - field 4 (`member` #1): proto3-omitted zero `member_id = 0`, `status = 1`
///   (`0x22 0x02 [0x10 0x01]`)
/// - field 4 (`member` #2): `member_id = 1`, proto3-omitted zero `status = 0`,
///   length-delimited opaque field 4 `[0xaa, 0xbb]`
///   (`0x22 0x06 [0x08 0x01 0x22 0x02 0xaa 0xbb]`)
const WIRE_AV_LITERAL: &[u8] = &[
    0x18, 0x01, 0x22, 0x02, 0x10, 0x01, 0x22, 0x06, 0x08, 0x01, 0x22, 0x02, 0xaa, 0xbb,
];

fn empty_ack_reply() -> Vec<u8> {
    host_reply(&p::bytes(
        1,
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 0),
            p::uint(4, 99),
            p::bytes(5, b"ack-cursor"),
            p::bytes(6, &p::message(&[p::uint(1, 0), p::bytes(3, b"")]).unwrap()),
            p::bytes(7, &p::uint(14, 0)),
        ])
        .unwrap(),
    ))
}

fn item(kind: u64, body: &[u8]) -> Vec<u8> {
    p::message(&[p::uint(1, kind), p::bytes(2, body)]).unwrap()
}

fn roster_item(sequence: u64, peer_member: u16, own_status: u32, peer_status: u32) -> Vec<u8> {
    item(
        10,
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, sequence),
            p::bytes(4, &member("own", 0, own_status)),
            p::bytes(4, &member("peer", peer_member, peer_status)),
        ])
        .unwrap(),
    )
}

fn av_item(sequence: u32, members: &[(u16, u32)]) -> Vec<u8> {
    let mut fields = vec![p::uint(3, u64::from(sequence))];
    for &(member_id, status) in members {
        fields.push(p::bytes(
            4,
            &p::message(&[
                p::uint(1, u64::from(member_id)),
                p::uint(2, u64::from(status)),
            ])
            .unwrap(),
        ));
    }
    item(12, &p::message(&fields).unwrap())
}

fn live_sync_reply(notifies: &[Vec<Vec<u8>>], cursor: &[u8]) -> Vec<u8> {
    let mut sync_items = Vec::new();
    for entries in notifies {
        let mut notify_fields = vec![p::uint(3, 7), p::uint(4, 9)];
        for entry in entries {
            notify_fields.push(p::bytes(5, entry));
        }
        let notify = p::message(&notify_fields).unwrap();
        let msg = p::message(&[p::uint(1, 10002), p::bytes(2, &notify)]).unwrap();
        sync_items.push(p::bytes(1, &item(1, &msg)));
    }
    sync_items.push(p::bytes(2, cursor));
    host_reply(&p::message(&sync_items).unwrap())
}

fn unbound_session(wire: &FakeTransport, state: &mut AccountState) -> NativeIncomingSession {
    let mut s = session(wire, state);
    s.invite.caller_member = None;
    s.ringing_ack(wire, state, authority(), tasks(1)).unwrap();
    assert!(!s
        .base
        .active
        .as_ref()
        .unwrap()
        .original_members
        .contains_key("peer"));
    s
}

#[test]
fn av_before_roster_in_one_live_sync_batch_binds_and_promotes_literal_wire_av() {
    // Both within one notify item list and across separate SyncItems in one reply.
    for separate_sync_items in [false, true] {
        let av_entry = item(12, WIRE_AV_LITERAL);
        let roster_entry = roster_item(1, 1, 3, 1);
        let sync = if separate_sync_items {
            live_sync_reply(&[vec![av_entry], vec![roster_entry]], b"c1")
        } else {
            live_sync_reply(&[vec![av_entry, roster_entry]], b"c1")
        };
        let wire = transport(vec![
            (CallHostRoute::AppAuth, auth_reply()),
            (CallHostRoute::RingingAck, empty_ack_reply()),
            (CallHostRoute::LiveSync, sync),
        ]);
        let mut st = state();
        let mut s = unbound_session(&wire, &mut st);

        assert_eq!(
            s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
            SyncProgress::Waiting
        );
        assert_eq!(s.invite.caller_member, Some(1));
        let active = s.base.active.as_ref().unwrap();
        assert!(active.unbound_peer_openid.is_none());
        assert!(active.pending_unbound_av.is_none());
        assert_eq!(active.av_sequence, 1);
        assert_eq!(active.av.get(&0).map(|(status, _)| *status), Some(1));
        assert_eq!(active.av.get(&1).map(|(status, _)| *status), Some(0));
    }
}

#[test]
fn av_in_earlier_poll_keeps_only_newest_sequence_until_later_roster_poll() {
    let poll1 = live_sync_reply(
        &[vec![
            item(12, WIRE_AV_LITERAL),
            av_item(4, &[(0, 1), (1, 1)]),
            // Older sequence after seq 4 must not replace the newest staged item.
            av_item(2, &[(0, 0), (1, 0)]),
        ]],
        b"c1",
    );
    let poll2 = live_sync_reply(&[vec![roster_item(1, 1, 3, 1)]], b"c2");
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (CallHostRoute::LiveSync, poll1),
        (CallHostRoute::LiveSync, poll2),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);

    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    assert!(s.invite.caller_member.is_none());
    let staged = s
        .base
        .active
        .as_ref()
        .unwrap()
        .pending_unbound_av
        .as_ref()
        .expect("newest AV staged while unbound");
    assert_eq!(staged.sequence, 4);
    assert_eq!(staged.snapshot.get(&1).map(|(status, _)| *status), Some(1));
    assert_eq!(s.base.active.as_ref().unwrap().av_sequence, 0);

    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
        SyncProgress::Waiting
    );
    assert_eq!(s.invite.caller_member, Some(1));
    let active = s.base.active.as_ref().unwrap();
    assert!(active.pending_unbound_av.is_none());
    assert_eq!(active.av_sequence, 4);
    assert_eq!(active.av.get(&1).map(|(status, _)| *status), Some(1));
}

#[test]
fn av_never_followed_by_roster_rings_cleanly_through_accept_timeout() {
    let poll1 = live_sync_reply(&[vec![item(12, WIRE_AV_LITERAL)]], b"c1");
    let poll2 = host_reply(&p::bytes(2, b"c2"));
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (CallHostRoute::LiveSync, poll1),
        (CallHostRoute::LiveSync, poll2),
        (CallHostRoute::Transfer, exit_reply()),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);

    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
        SyncProgress::Waiting
    );
    assert_eq!(s.phase(), IncomingPhase::Acknowledged);
    s.accept_timeout(&wire, &mut st, authority(), tasks(4))
        .unwrap();
    assert_eq!(s.phase(), IncomingPhase::Finished);
}

#[test]
fn accept_while_av_is_still_staged_joins_and_clears_staging() {
    let poll1 = live_sync_reply(&[vec![item(12, WIRE_AV_LITERAL)]], b"c1");
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (CallHostRoute::LiveSync, poll1),
        (CallHostRoute::Transfer, join_reply(17, false)),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);

    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    assert!(s.base.active.as_ref().unwrap().pending_unbound_av.is_some());

    s.accept(&wire, &mut st, authority(), tasks(3)).unwrap();
    assert_eq!(s.phase(), IncomingPhase::Joined);
    let active = s.base.active.as_ref().unwrap();
    assert!(active.pending_unbound_av.is_none());
    assert!(active.unbound_peer_openid.is_none());
    assert_eq!(active.original_members["peer"].member, 1);
}

#[test]
fn mismatching_staged_av_member_fails_on_roster_binding_matching_bound_mismatch() {
    // Same-batch mismatch: staged AV carries member 9 while roster binds peer = 1.
    let mismatch_batch = live_sync_reply(
        &[vec![av_item(2, &[(0, 1), (9, 1)]), roster_item(1, 1, 3, 1)]],
        b"c1",
    );
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (CallHostRoute::LiveSync, mismatch_batch),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    let err = s.poll(&wire, &mut st, authority(), tasks(2)).unwrap_err();
    assert!(err.to_string().contains("Unexpected AV member"), "{err:#}");
    assert_eq!(s.phase(), IncomingPhase::Uncertain);

    // Unbound AV carrying two distinct non-own members fails immediately.
    let two_unknown = live_sync_reply(&[vec![av_item(2, &[(1, 1), (9, 1)])]], b"c1");
    let wire2 = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (CallHostRoute::LiveSync, two_unknown),
    ]);
    let mut st2 = state();
    let mut s2 = unbound_session(&wire2, &mut st2);
    let err2 = s2
        .poll(&wire2, &mut st2, authority(), tasks(2))
        .unwrap_err();
    assert!(
        err2.to_string().contains("Unexpected AV member"),
        "{err2:#}"
    );
    assert_eq!(s2.phase(), IncomingPhase::Uncertain);
}

#[test]
fn cancel_while_av_is_staged_retires_offer_cleanly() {
    let poll1 = live_sync_reply(&[vec![item(12, WIRE_AV_LITERAL)]], b"c1");
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (CallHostRoute::LiveSync, poll1),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);

    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    assert!(s.base.active.as_ref().unwrap().pending_unbound_av.is_some());

    let cancel = CancelNotification::decode(
        &p::message(&[p::uint(1, 7), p::uint(2, 9), p::uint(3, 0)]).unwrap(),
    )
    .unwrap();
    assert!(s.retire_cancel(&st, authority(), &cancel).unwrap());
    assert_eq!(s.phase(), IncomingPhase::Finished);
}

#[test]
fn multi_snapshot_and_zero_sequence_unbound_av_enforce_member_validation() {
    // 1. Superseded earlier mismatch (seq 1 {0,9} -> seq 2 {0,1}) fails on the 2nd AV.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(
                &[vec![
                    av_item(1, &[(0, 1), (9, 1)]),
                    av_item(2, &[(0, 1), (1, 1)]),
                    roster_item(1, 1, 3, 1),
                ]],
                b"c1",
            ),
        ),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    let err = s.poll(&wire, &mut st, authority(), tasks(2)).unwrap_err();
    assert!(err.to_string().contains("Unexpected AV member"), "{err:#}");

    // 2. Stale mismatch after newer AV (seq 2 {0,1} -> seq 1 {0,9}) fails immediately.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(
                &[vec![
                    av_item(2, &[(0, 1), (1, 1)]),
                    av_item(1, &[(0, 1), (9, 1)]),
                ]],
                b"c1",
            ),
        ),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    let err = s.poll(&wire, &mut st, authority(), tasks(2)).unwrap_err();
    assert!(err.to_string().contains("Unexpected AV member"), "{err:#}");

    // 3. Own-only seq 2 followed by stale seq 1 {0,9} latches member 9 and fails on roster(1).
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(
                &[vec![
                    av_item(2, &[(0, 1)]),
                    av_item(1, &[(0, 1), (9, 1)]),
                    roster_item(1, 1, 3, 1),
                ]],
                b"c1",
            ),
        ),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    let err = s.poll(&wire, &mut st, authority(), tasks(2)).unwrap_err();
    assert!(err.to_string().contains("Unexpected AV member"), "{err:#}");

    // 4. Sequence 0 with valid peer does not advance av_sequence, but invalid peer still fails.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(
                &[vec![av_item(0, &[(0, 1), (1, 1)]), roster_item(1, 1, 3, 1)]],
                b"c1",
            ),
        ),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    let active = s.base.active.as_ref().unwrap();
    assert_eq!(active.av_sequence, 0);
    assert!(active.av.is_empty());

    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(
                &[vec![av_item(0, &[(0, 1), (9, 1)]), roster_item(1, 1, 3, 1)]],
                b"c1",
            ),
        ),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    let err = s.poll(&wire, &mut st, authority(), tasks(2)).unwrap_err();
    assert!(err.to_string().contains("Unexpected AV member"), "{err:#}");

    // 5. Duplicate own or duplicate unknown peer in one unbound AV fails immediately.
    for dup in [&[(0, 1), (0, 1)][..], &[(1, 1), (1, 1)][..]] {
        let wire = transport(vec![
            (CallHostRoute::AppAuth, auth_reply()),
            (CallHostRoute::RingingAck, empty_ack_reply()),
            (
                CallHostRoute::LiveSync,
                live_sync_reply(&[vec![av_item(1, dup)]], b"c1"),
            ),
        ]);
        let mut st = state();
        let mut s = unbound_session(&wire, &mut st);
        let err = s.poll(&wire, &mut st, authority(), tasks(2)).unwrap_err();
        assert!(err.to_string().contains("Unexpected AV member"), "{err:#}");
    }
}

#[test]
fn cross_poll_mismatch_preserves_cursor_and_ringing_exits_and_post_promotion_work() {
    // Cross-poll mismatch rolls back: cursor stays c1 and caller_member stays None.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(&[vec![av_item(2, &[(0, 1), (9, 1)])]], b"c1"),
        ),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(&[vec![roster_item(1, 1, 3, 1)]], b"c2"),
        ),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    let err = s.poll(&wire, &mut st, authority(), tasks(3)).unwrap_err();
    assert!(err.to_string().contains("Unexpected AV member"), "{err:#}");
    assert_eq!(s.phase(), IncomingPhase::Uncertain);
    assert!(s.invite.caller_member.is_none());
    assert_eq!(s.base.active.as_ref().unwrap().cookies, b"c1");

    // Reject while AV is staged finishes cleanly.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(&[vec![item(12, WIRE_AV_LITERAL)]], b"c1"),
        ),
        (
            CallHostRoute::Transfer,
            wrapped_reply(
                3095,
                &p::message(&[p::uint(1, 7), p::uint(2, 9), p::bytes(3, &[])]).unwrap(),
            ),
        ),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    s.reject(&wire, &mut st, authority(), tasks(3)).unwrap();
    assert_eq!(s.phase(), IncomingPhase::Finished);

    // LocalStop (handled elsewhere, peer omitted from roster) while AV is staged finishes cleanly.
    let own_only_stop = item(
        10,
        &p::message(&[
            p::uint(1, 7),
            p::uint(2, 9),
            p::uint(3, 1),
            p::bytes(4, &member("own", 0, 4)),
        ])
        .unwrap(),
    );
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(&[vec![item(12, WIRE_AV_LITERAL)]], b"c1"),
        ),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(&[vec![own_only_stop]], b"c2"),
        ),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    assert!(matches!(
        s.poll(&wire, &mut st, authority(), tasks(3)).unwrap(),
        SyncProgress::Terminal(RemoteTermination::LocalStop(_))
    ));
    assert_eq!(s.phase(), IncomingPhase::Finished);

    // Post-promotion bound AV: stale seq is ignored, newer seq is applied.
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
        (
            CallHostRoute::LiveSync,
            live_sync_reply(
                &[vec![
                    av_item(3, &[(0, 1), (1, 1)]),
                    roster_item(1, 1, 3, 1),
                    av_item(2, &[(0, 0), (1, 0)]),
                    av_item(5, &[(0, 1), (1, 0)]),
                ]],
                b"c1",
            ),
        ),
    ]);
    let mut st = state();
    let mut s = unbound_session(&wire, &mut st);
    assert_eq!(
        s.poll(&wire, &mut st, authority(), tasks(2)).unwrap(),
        SyncProgress::Waiting
    );
    let active = s.base.active.as_ref().unwrap();
    assert_eq!(active.av_sequence, 5);
    assert_eq!(active.av.get(&1).map(|(status, _)| *status), Some(0));
}

#[test]
fn unbound_av_staging_stays_fail_closed_outside_ringing_callee() {
    let wire = transport(vec![
        (CallHostRoute::AppAuth, auth_reply()),
        (CallHostRoute::RingingAck, empty_ack_reply()),
    ]);
    let mut st = state();
    let s = unbound_session(&wire, &mut st);
    let base_active = s.base.active.as_ref().unwrap().clone();

    // Non-callee origin rejects unbound AV.
    let mut active = base_active.clone();
    let err = av::apply_live_sync_av(
        &mut active,
        WIRE_AV_LITERAL,
        "own",
        termination::Origin::Caller,
        3,
        false,
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("Call AV arrived before caller member binding"),
        "{err:#}"
    );

    // Non-ringing local_status (e.g. joined = 1) rejects unbound AV.
    let mut active = base_active.clone();
    let err = av::apply_live_sync_av(
        &mut active,
        WIRE_AV_LITERAL,
        "own",
        termination::Origin::Callee,
        1,
        false,
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("Call AV arrived before caller member binding"),
        "{err:#}"
    );

    // Missing unbound_peer_openid rejects unbound AV.
    let mut active = base_active;
    active.unbound_peer_openid = None;
    let err = av::apply_live_sync_av(
        &mut active,
        WIRE_AV_LITERAL,
        "own",
        termination::Origin::Callee,
        3,
        false,
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("Call AV arrived before caller member binding"),
        "{err:#}"
    );
}
