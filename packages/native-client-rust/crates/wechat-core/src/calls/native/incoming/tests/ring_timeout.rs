//! The unanswered offer's ring limit, matching the official AcceptTimeout:
//! one Exit with reason 4 and talk_fail 1, never Reject. Each test rings with a
//! limit far longer than the test and ends it with `expire_incoming`, so nothing
//! depends on how fast setup runs and nothing measures elapsed time.
use super::*;

/// Only `expire_incoming` ends a ring this long within a test.
const LONG_RING: Duration = Duration::from_secs(600);

impl Fixture {
    /// Offer the synthetic invitation, as `after_sync_staged` does for a live one.
    fn ring(&self) {
        let service = self.core.call_service("one").unwrap();
        service.ingest_incoming(self.notification(false, 0), LONG_RING);
    }
    /// Let the offer's ring limit pass now.
    fn expire(&self, offer: &CallOffer) {
        let service = self.core.call_service("one").unwrap();
        assert!(service.expire_incoming(&offer.call_id), "offer ended");
    }
    /// Wait for the next parked pre-answer poll, or held Exit, to begin.
    async fn entered(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.host.gate.entered.notified())
            .await
            .expect("synthetic host entry");
    }
    /// Wait until the actor has recorded its outcome and the call slot is free.
    /// A Cancel can free the slot before the actor records its outcome.
    async fn ended(&self) -> BackendOutcome {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let done = {
                    let active = self.backend.inner.active.lock().unwrap();
                    active
                        .as_ref()
                        .and_then(|worker| *worker.done.lock().unwrap())
                };
                if let Some(done) = done {
                    if !self.snapshot().await.availability.busy {
                        return done;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("call end deadline")
    }
    fn transfers(&self) -> Vec<Option<u32>> {
        let seen = self.host.seen().into_iter();
        let transfers = seen.filter(|(route, _)| *route == CallHostRoute::Transfer);
        transfers.map(|(_, command)| command).collect()
    }
    /// Outcomes of the transfer call actions (Join, Exit) recorded for `offer`.
    fn transfer_outcomes(&self, offer: &CallOffer) -> Vec<String> {
        let actions = self.core.store.call_action_records("one", &offer.call_id);
        let actions = actions.unwrap().into_iter().filter(|a| a.route == 11421);
        actions.map(|action| action.outcome).collect()
    }
    /// Stage the caller's Cancel and wait until it fences this actor. An actor
    /// that isn't held may take the Cancel, and end, before this looks.
    async fn cancel_arrives(&self) {
        self.stage(true, 0);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let worker = self.backend.inner.active.lock().unwrap().clone().unwrap();
                let ended = worker.done.lock().unwrap().is_some();
                if ended || worker.incoming.as_ref().unwrap().cancellation_pending() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("fenced cancellation");
    }
    /// Wait until the Join transfer has been handed to the synthetic host.
    async fn joined(&self) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !self.transfers().contains(&Some(3361)) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("Join deadline");
    }
}

async fn answer(f: &Fixture, client: &ControlConnection, offer: &CallOffer, id: &str) {
    let command = CallCommand::Answer {
        request_id: id.into(),
        call_id: offer.call_id.clone(),
        expected_revision: offer.revision,
        camera_enabled: None,
        muted: None,
    };
    let service = f.core.call_service("one").unwrap();
    service.command(&client.client_id, command).await.unwrap();
}

#[tokio::test]
async fn unanswered_offer_is_interrupted_and_exits_once_at_its_ring_limit() {
    // The pre-answer poll stays parked until something interrupts it, so only
    // the ring limit can end this offer.
    let f = Fixture::new(Case::ParkIncomingSync);
    let mut client = f.client().await;
    f.ring();
    let offer = f.offer().await;
    f.entered().await;
    // Still offered while ringing: nothing has been sent to end it.
    assert!(f.snapshot().await.current_offer.is_some());
    assert!(f.transfers().is_empty());
    f.expire(&offer);
    assert!(matches!(f.ended().await, BackendOutcome::Ended));
    assert_eq!(f.host.exits.lock().unwrap().as_slice(), [[0, 4, 1]]);
    assert_eq!(f.transfers(), [Some(3380)]);
    assert!(!f
        .host
        .seen()
        .iter()
        .any(|(route, _)| matches!(route, CallHostRoute::Invite | CallHostRoute::Cancel)));
    assert_eq!(f.transfer_outcomes(&offer), ["received"]);
    assert!(!f.core.store.has_unresolved_call("one").unwrap());
    // The ended offer can no longer be answered, and no Join is attempted.
    answer(&f, &client, &offer, "late").await;
    assert_eq!(result(&mut client, "late").await, CallCommandStatus::Error);
    assert_eq!(f.transfers(), [Some(3380)]);
}

#[tokio::test]
async fn answered_offer_is_not_ended_when_its_ring_limit_passes() {
    let f = Fixture::new(Case::Normal);
    let mut client = f.client().await;
    f.ring();
    let offer = f.offer().await;
    answer(&f, &client, &offer, "answer").await;
    assert_eq!(
        result(&mut client, "answer").await,
        CallCommandStatus::Accepted
    );
    f.joined().await;
    let admitted = owned_state(&mut client, CallState::Connecting, offer.revision + 2).await;
    f.expire(&offer);
    // Passing the ring limit must not end the joined call; wait for an active
    // LiveSync poll after expiry, then end the call explicitly with Hangup.
    let polls_at_expiry = f
        .host
        .seen()
        .iter()
        .filter(|(route, _)| *route == CallHostRoute::LiveSync)
        .count();
    tokio::time::timeout(Duration::from_secs(30), async {
        while f
            .host
            .seen()
            .iter()
            .filter(|(route, _)| *route == CallHostRoute::LiveSync)
            .count()
            <= polls_at_expiry
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("joined LiveSync after ring expiry");
    assert!(f.snapshot().await.current_call.is_some());
    assert_eq!(f.transfers(), [Some(3361)]);
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Hangup {
                request_id: "hangup".into(),
                call_id: admitted.call_id,
                expected_revision: admitted.revision,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "hangup").await,
        CallCommandStatus::Accepted
    );
    assert!(matches!(f.ended().await, BackendOutcome::Ended));
    assert_eq!(f.transfers(), [Some(3361), Some(3380)]);
    assert_eq!(f.host.exits.lock().unwrap().as_slice(), [[3, 1, 1]]);
}

#[tokio::test]
async fn lost_ring_timeout_exit_reply_needs_review_and_the_call_still_closes() {
    let f = Fixture::new(Case::LostOwnerExit);
    let _client = f.client().await;
    f.ring();
    let offer = f.offer().await;
    f.expire(&offer);
    assert!(matches!(f.ended().await, BackendOutcome::Uncertain));
    assert_eq!(f.host.exits.lock().unwrap().as_slice(), [[0, 4, 1]]);
    assert_eq!(f.transfer_outcomes(&offer), ["needs_review"]);
    let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
    assert!(worker.locally_closed.load(Ordering::Acquire));
    let status = f.core.store.call_session_status("one", &offer.call_id);
    let status = status.unwrap().unwrap();
    assert!(status.local_closed && !status.remote_terminal_confirmed);
    assert!(!f.core.store.has_unresolved_call("one").unwrap());
}

#[tokio::test]
async fn cancel_that_arrived_by_the_ring_limit_ends_the_offer_without_an_exit() {
    let f = Fixture::new(Case::ParkIncomingSync);
    let _client = f.client().await;
    f.ring();
    let offer = f.offer().await;
    f.entered().await;
    f.cancel_arrives().await;
    // On a busy machine the Cancel may have ended the offer by now.
    let service = f.core.call_service("one").unwrap();
    let _ = service.expire_incoming(&offer.call_id);
    assert!(matches!(f.ended().await, BackendOutcome::Ended));
    assert!(f.transfers().is_empty());
    assert!(f.host.exits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancel_arriving_before_the_exit_handoff_stops_the_exit() {
    let f = Fixture::new(Case::HoldTimeoutExit);
    let _client = f.client().await;
    f.ring();
    let offer = f.offer().await;
    f.expire(&offer);
    // The Exit is prepared and held just before handoff; the Cancel lands now.
    f.entered().await;
    f.cancel_arrives().await;
    f.host.gate.release();
    assert!(matches!(f.ended().await, BackendOutcome::Ended));
    assert!(f.transfers().is_empty());
    assert!(f.host.exits.lock().unwrap().is_empty());
    assert_eq!(f.transfer_outcomes(&offer), ["not_submitted"]);
}

#[tokio::test]
async fn accepted_answer_that_is_never_delivered_ends_without_an_exit() {
    let f = Fixture::new(Case::ParkIncomingSync);
    let mut client = f.client().await;
    f.ring();
    let offer = f.offer().await;
    f.entered().await;
    // Fill the parked actor's eight-command mailbox with Cancels for another
    // member, so the accepted Answer cannot be delivered and the broker marks
    // the call uncertain while its owner stays connected.
    let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
    let mailbox = worker.incoming.clone().unwrap();
    for _ in 0..8 {
        let (result, _) = oneshot::channel();
        let note = f.cancellation(9);
        let command = Command::Cancel {
            note,
            fenced: false,
            result,
        };
        mailbox.send.try_send(command).unwrap();
    }
    answer(&f, &client, &offer, "answer").await;
    assert_eq!(
        result(&mut client, "answer").await,
        CallCommandStatus::Accepted
    );
    assert!(matches!(f.ended().await, BackendOutcome::Uncertain));
    assert!(f.transfers().is_empty());
    assert!(f.host.exits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn brief_listener_gap_during_the_pre_answer_poll_keeps_the_offer() {
    let f = Fixture::new(Case::ParkIncomingSync);
    let mut client = f.client().await;
    f.ring();
    let offer = f.offer().await;
    f.entered().await;
    // The listener drops readiness for several of the poll's 20 ms checks and
    // comes back before the poll returns, as a reconnecting WebSocket would.
    set_ready(&f, &mut client, false).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    set_ready(&f, &mut client, true).await;
    f.expire(&offer);
    assert!(matches!(f.ended().await, BackendOutcome::Ended));
    assert_eq!(f.host.exits.lock().unwrap().as_slice(), [[0, 4, 1]]);
}

async fn set_ready(f: &Fixture, client: &mut ControlConnection, ready: bool) {
    let id = format!("ready-{ready}");
    let command = CallCommand::Ready {
        request_id: id.clone(),
        ready,
        format: CallAudioFormat::default(),
        video: None,
        scope: ready.then_some(CallReadyScope::All),
    };
    let service = f.core.call_service("one").unwrap();
    service.command(&client.client_id, command).await.unwrap();
    assert_eq!(result(client, &id).await, CallCommandStatus::Accepted);
}
