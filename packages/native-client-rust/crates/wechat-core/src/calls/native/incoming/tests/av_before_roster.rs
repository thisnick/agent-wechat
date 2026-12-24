//! End-to-end incoming actor tests taking the unparked `LiveSync` production
//! path when an AV snapshot (`kind = 12`) arrives before a roster (`kind = 10`)
//! binds the caller's member ID.
use super::*;

/// Hand-assembled protobuf wire bytes for `LiveSync` item `kind = 12` matching
/// `OWN` (`member_id = 0`, proto3-omitted) and `PEER_MEMBER` (`7`, muted = 0
/// omitted) with opaque field 4 `[0xaa, 0xbb]`, not produced by our encoder.
const WIRE_AV_FOR_PEER_7: &[u8] = &[
    0x18, 0x01, 0x22, 0x02, 0x10, 0x01, 0x22, 0x06, 0x08, 0x07, 0x22, 0x02, 0xaa, 0xbb,
];

fn item(kind: u64, body: &[u8]) -> Vec<u8> {
    p::message(&[p::uint(1, kind), p::bytes(2, body)]).unwrap()
}

fn live_sync_with_items(entries: &[Vec<u8>], cursor: &[u8]) -> Vec<u8> {
    let mut notify_fields = vec![p::uint(3, ROOM), p::uint(4, ROOM_KEY)];
    for entry in entries {
        notify_fields.push(p::bytes(5, entry));
    }
    let notify = p::message(&notify_fields).unwrap();
    let msg = p::message(&[p::uint(1, 10002), p::bytes(2, &notify)]).unwrap();
    host_reply(&p::message(&[p::bytes(1, &item(1, &msg)), p::bytes(2, cursor)]).unwrap())
}

fn roster_entry(sequence: u64) -> Vec<u8> {
    item(
        10,
        &p::message(&[
            p::uint(1, ROOM),
            p::uint(2, ROOM_KEY),
            p::uint(3, sequence),
            p::bytes(4, &member(OWN, b"self-open", 0, 3)),
            p::bytes(4, &member(PEER, b"peer-open", PEER_MEMBER, 1)),
        ])
        .unwrap(),
    )
}

fn av_entry(sequence: u64, peer_status: u64) -> Vec<u8> {
    item(
        12,
        &p::message(&[
            p::uint(3, sequence),
            p::bytes(4, &p::message(&[p::uint(1, 0), p::uint(2, 1)]).unwrap()),
            p::bytes(
                4,
                &p::message(&[p::uint(1, u64::from(PEER_MEMBER)), p::uint(2, peer_status)])
                    .unwrap(),
            ),
        ])
        .unwrap(),
    )
}

async fn wait_live_sync_count(f: &Fixture, target: usize) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let notified = f.host.live_sync_seen.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let count = f
                .host
                .seen()
                .iter()
                .filter(|(route, _)| *route == CallHostRoute::LiveSync)
                .count();
            if count >= target {
                return;
            }
            notified.await;
        }
    })
    .await
    .expect("live sync poll count deadline");
}

#[tokio::test]
async fn ringing_offer_survives_av_before_roster_polls_and_answers_cleanly() {
    let f = Fixture::new(Case::Normal);
    {
        let mut queue = f.host.live_sync_replies.lock().unwrap();
        // Poll 1: AV only (seq 1, caller member still unbound).
        queue.push_back(live_sync_with_items(&[item(12, WIRE_AV_FOR_PEER_7)], b"c1"));
        // Poll 2: newer AV (seq 2) followed by roster in the same LiveSync batch.
        queue.push_back(live_sync_with_items(
            &[av_entry(2, 1), roster_entry(1)],
            b"c2",
        ));
    }
    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;

    // Wait for Poll 1 and Poll 2 to be processed and enter Poll 3.
    wait_live_sync_count(&f, 3).await;
    assert!(f.host.live_sync_replies.lock().unwrap().is_empty());

    let snap = f.snapshot().await;
    assert_eq!(
        snap.current_offer.as_ref().map(|o| o.call_id.as_str()),
        Some(offer.call_id.as_str()),
        "offer must stay alive after AV-before-roster polls"
    );

    let service = f.core.call_service("one").unwrap();
    service
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "ans-1".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "ans-1").await,
        CallCommandStatus::Accepted
    );

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if f.snapshot()
                .await
                .current_call
                .as_ref()
                .is_some_and(|c| matches!(c.state, CallState::Connecting | CallState::Connected))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("answered call state deadline");

    // End cleanly via remote hangup.
    f.host.peer_end.store(4, Ordering::Release);
    f.finished().await;
    let status = f
        .core
        .store
        .call_session_status("one", &offer.call_id)
        .unwrap()
        .expect("call session status");
    assert!(status.remote_terminal_confirmed);
}

#[tokio::test]
async fn ringing_offer_answers_cleanly_while_av_is_still_staged() {
    let f = Fixture::new(Case::Normal);
    f.host
        .live_sync_replies
        .lock()
        .unwrap()
        .push_back(live_sync_with_items(&[item(12, WIRE_AV_FOR_PEER_7)], b"c1"));
    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;

    // Wait for Poll 1 (AV staged, no roster) and Poll 2 (empty cursor) to prove
    // the offer survives unbound AV without any roster arriving before Answer.
    wait_live_sync_count(&f, 2).await;
    assert_eq!(
        f.snapshot()
            .await
            .current_offer
            .as_ref()
            .map(|o| o.call_id.as_str()),
        Some(offer.call_id.as_str())
    );

    let service = f.core.call_service("one").unwrap();
    service
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "ans-staged".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "ans-staged").await,
        CallCommandStatus::Accepted
    );

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if f.snapshot()
                .await
                .current_call
                .as_ref()
                .is_some_and(|c| matches!(c.state, CallState::Connecting | CallState::Connected))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("answered call state deadline");

    f.host.peer_end.store(4, Ordering::Release);
    f.finished().await;
    let status = f
        .core
        .store
        .call_session_status("one", &offer.call_id)
        .unwrap()
        .expect("call session status");
    assert!(status.remote_terminal_confirmed);
}

#[tokio::test]
async fn ringing_offer_with_staged_av_handles_cancel_cleanly() {
    let f = Fixture::new(Case::Normal);
    f.host
        .live_sync_replies
        .lock()
        .unwrap()
        .push_back(live_sync_with_items(&[item(12, WIRE_AV_FOR_PEER_7)], b"c1"));
    let _client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;

    // Wait for Poll 1 (AV staged, no roster) and Poll 2 to prove Poll 1 succeeded.
    wait_live_sync_count(&f, 2).await;
    assert_eq!(
        f.snapshot()
            .await
            .current_offer
            .as_ref()
            .map(|o| o.call_id.as_str()),
        Some(offer.call_id.as_str())
    );

    f.stage(true, 0);
    f.finished().await;
    let status = f
        .core
        .store
        .call_session_status("one", &offer.call_id)
        .unwrap()
        .expect("call session status");
    assert!(status.remote_terminal_confirmed);
    assert!(!f
        .host
        .seen()
        .iter()
        .any(|(route, _)| *route == CallHostRoute::Transfer));
}

#[tokio::test]
async fn ringing_offer_with_staged_av_never_followed_by_roster_exits_at_ring_limit() {
    let f = Fixture::new(Case::Normal);
    f.host
        .live_sync_replies
        .lock()
        .unwrap()
        .push_back(live_sync_with_items(&[item(12, WIRE_AV_FOR_PEER_7)], b"c1"));
    let _client = f.client().await;
    let service = f.core.call_service("one").unwrap();
    service.ingest_incoming(f.notification(false, 0), Duration::from_secs(600));
    let offer = f.offer().await;

    // Wait for Poll 1 (AV staged, no roster) and Poll 2 (empty cursor) to confirm
    // the offer stays alive without a roster until the ring limit expires.
    wait_live_sync_count(&f, 2).await;
    assert_eq!(
        f.snapshot()
            .await
            .current_offer
            .as_ref()
            .map(|o| o.call_id.as_str()),
        Some(offer.call_id.as_str())
    );

    assert!(service.expire_incoming(&offer.call_id));
    f.finished().await;
    assert_eq!(f.host.exits.lock().unwrap().as_slice(), [[0, 4, 1]]);
    let status = f
        .core
        .store
        .call_session_status("one", &offer.call_id)
        .unwrap()
        .expect("call session status");
    assert!(status.remote_terminal_confirmed);
}
