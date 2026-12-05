//! The unanswered offer's ring limit, matching the official AcceptTimeout:
//! one Exit with reason 4 and talk_fail 1, never Reject. The limits here are
//! short stand-ins for the official 58 seconds; nothing measures elapsed time.
use super::*;

impl Fixture {
    /// Offer the synthetic invitation with `limit` as its ring limit, the
    /// value `after_sync_staged` derives for a live direct invitation.
    fn ring(&self, limit: Duration) {
        let service = self.core.call_service("one").unwrap();
        service.ingest_incoming(self.notification(false, 0), limit);
    }
    /// Wait until the call slot is free again and the actor has finished.
    async fn ended(&self) -> Option<BackendOutcome> {
        tokio::time::timeout(Duration::from_secs(10), async {
            while self.snapshot().await.availability.busy {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("call end deadline");
        let active = self.backend.inner.active.lock().unwrap();
        active
            .as_ref()
            .and_then(|worker| *worker.done.lock().unwrap())
    }
    fn transfers(&self) -> Vec<Option<u32>> {
        let seen = self.host.seen().into_iter();
        let transfers = seen.filter(|(route, _)| *route == CallHostRoute::Transfer);
        transfers.map(|(_, command)| command).collect()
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
    // The pre-answer poll is parked until something interrupts it, so only the
    // ring limit can end this offer. It must outlast the first answer window.
    let f = Fixture::new(Case::ParkIncomingSync);
    let mut client = f.client().await;
    f.ring(FIRST_ANSWER_WINDOW + Duration::from_millis(1500));
    let offer = f.offer().await;
    tokio::time::timeout(Duration::from_secs(5), f.host.gate.entered.notified())
        .await
        .expect("parked pre-answer poll");
    // Still offered while ringing: nothing has been sent to end it.
    assert!(f.snapshot().await.current_offer.is_some());
    assert!(f.transfers().is_empty());
    assert!(f.host.exits.lock().unwrap().is_empty());
    assert!(matches!(f.ended().await, Some(BackendOutcome::Ended)));
    assert_eq!(f.host.exits.lock().unwrap().as_slice(), [[0, 4, 1]]);
    assert_eq!(f.transfers(), [Some(3380)]);
    assert!(!f
        .host
        .seen()
        .iter()
        .any(|(route, _)| matches!(route, CallHostRoute::Invite | CallHostRoute::Cancel)));
    let actions = f.core.store.call_action_records("one", &offer.call_id);
    let actions = actions.unwrap();
    let exits: Vec<_> = actions.iter().filter(|a| a.route == 11421).collect();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].outcome, "received");
    assert!(!f.core.store.has_unresolved_call("one").unwrap());
    // The ended offer can no longer be answered, and no Join is attempted.
    answer(&f, &client, &offer, "late").await;
    assert_eq!(result(&mut client, "late").await, CallCommandStatus::Error);
    assert_eq!(f.transfers(), [Some(3380)]);
}

#[tokio::test]
async fn offer_answered_before_its_ring_limit_joins_and_never_sends_the_timeout_exit() {
    let f = Fixture::new(Case::Normal);
    let mut client = f.client().await;
    f.ring(Duration::from_millis(800));
    let offer = f.offer().await;
    answer(&f, &client, &offer, "answer").await;
    assert_eq!(
        result(&mut client, "answer").await,
        CallCommandStatus::Accepted
    );
    // The fixture's two-second call limit, not the ring limit, ends this call.
    assert!(matches!(f.ended().await, Some(BackendOutcome::Ended)));
    assert_eq!(f.transfers(), [Some(3361), Some(3380)]);
    assert_eq!(f.host.exits.lock().unwrap().as_slice(), [[3, 1, 1]]);
}
