//! What happens to a start (dial or answer) whose result is still pending.
use super::*;

#[tokio::test]
async fn held_initial_start_is_revoked_by_cancel_or_disconnect_and_cannot_revive() {
    for (cancel, terminal) in [(true, false), (false, false), (true, true)] {
        let (backend, mut attempts) = FakeBackend::new();
        *backend.stop_outcome.lock().unwrap() = BackendOutcome::Uncertain;
        let service = Arc::new(CallService::new(backend.clone()));
        let mut owner = ready(&service, "a", "owner").await;
        service
            .command(&owner.client_id, dial("held-start"))
            .await
            .unwrap();
        let (_, call, _, _) = result(&mut owner, "held-start").await;
        let view = state(&mut owner, CallState::Dialing).await;
        let attempt = next_attempt(&mut attempts).await;
        assert!(attempt.sink.is_current());
        if cancel {
            service
                .command(
                    &owner.client_id,
                    CallCommand::Cancel {
                        request_id: "cancel-held".into(),
                        call_id: call.unwrap(),
                        expected_revision: view.revision,
                    },
                )
                .await
                .unwrap();
            assert_eq!(
                result(&mut owner, "cancel-held").await.0,
                CallCommandStatus::Accepted
            );
            assert!(attempts.try_recv().is_err());
        } else {
            service.disconnect(&owner.client_id).await;
        }
        assert!(!attempt.sink.is_current());
        attempt
            .reply
            .send(Ok(if terminal {
                BackendOutcome::Ended
            } else {
                BackendOutcome::Connected
            }))
            .unwrap_or_else(|_| panic!("held start outcome"));
        for _ in 0..100 {
            tokio::task::yield_now().await;
            if !service
                .current("a", "observer")
                .await
                .unwrap()
                .availability
                .busy
            {
                break;
            }
        }
        assert!(
            !service
                .current("a", "observer")
                .await
                .unwrap()
                .availability
                .busy
        );
        assert!(!attempt.sink.is_current());
    }
}

/// Dial and hand back the pending backend attempt.
async fn pending_dial(
    service: &Arc<CallService>,
    attempts: &mut mpsc::UnboundedReceiver<Attempt>,
    owner: &mut ControlConnection,
) -> (String, Attempt) {
    service
        .command(&owner.client_id, dial("dial"))
        .await
        .unwrap();
    let (_, call, _, _) = result(owner, "dial").await;
    (call.unwrap(), next_attempt(attempts).await)
}

/// Deliver `Admitted` and wait until the service has handled it.
async fn admit(service: &Arc<CallService>, attempt: Attempt) {
    let authority = attempt.request.ticket.authority().clone();
    let identity = attempt.request.ticket.identity();
    attempt
        .reply
        .send(Ok(BackendOutcome::Admitted))
        .unwrap_or_else(|_| panic!("pending start"));
    for _ in 0..100 {
        tokio::task::yield_now().await;
        let state = service.lock().unwrap();
        if state
            .ownership
            .pending_start(&authority, &identity)
            .is_none()
        {
            return;
        }
    }
    panic!("admission was not handled");
}

async fn cancel(
    service: &Arc<CallService>,
    owner: &mut ControlConnection,
    call_id: String,
    expected_revision: u32,
) {
    service
        .command(
            &owner.client_id,
            CallCommand::Cancel {
                request_id: "cancel".into(),
                call_id,
                expected_revision,
            },
        )
        .await
        .unwrap();
    assert_eq!(result(owner, "cancel").await.0, CallCommandStatus::Accepted);
}

fn states(connection: &mut ControlConnection) -> Vec<CallState> {
    let mut states = Vec::new();
    while let Ok(event) = connection.events.try_recv() {
        if let CallEvent::State { call } = event {
            states.push(call.state);
        }
    }
    states.dedup();
    states
}

/// Admit a start whose actor is already ending it, then let the actor finish.
async fn admit_and_end(
    service: &Arc<CallService>,
    attempt: Attempt,
    owner: &mut ControlConnection,
) {
    let sink = attempt.sink.clone();
    admit(service, attempt).await;
    sink.ended().await.unwrap();
    let seen = states(owner);
    assert!(!seen.contains(&CallState::Uncertain), "{seen:?}");
    assert_eq!(seen.last(), Some(&CallState::Ended));
}

// A peer that refuses at once lets the actor start ending the call before the
// service has handled its `Admitted` result. A cancel in that gap changes
// nothing.
#[tokio::test]
async fn admission_handled_after_the_actor_began_ending_is_not_uncertain() {
    for owner_also_cancels in [false, true] {
        let (backend, mut attempts) = FakeBackend::new();
        let service = Arc::new(CallService::new(backend));
        let mut owner = ready(&service, "a", "owner").await;
        let (call_id, attempt) = pending_dial(&service, &mut attempts, &mut owner).await;
        attempt.sink.ending().await.unwrap();
        let view = state(&mut owner, CallState::Ending).await;
        if owner_also_cancels {
            cancel(&service, &mut owner, call_id, view.revision).await;
        }
        admit_and_end(&service, attempt, &mut owner).await;
    }
}

// The same gap on an answered call, where the owner's way out is Hangup.
#[tokio::test]
async fn answer_admission_handled_after_the_actor_began_ending_is_not_uncertain() {
    for owner_also_hangs_up in [false, true] {
        let (backend, mut attempts) = FakeBackend::new();
        let service = Arc::new(CallService::new(backend));
        let mut owner = ready(&service, "a", "owner").await;
        service
            .offer(
                auth("a", "generation1"),
                "offered".into(),
                "synthetic-contact".into(),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        service
            .command(
                &owner.client_id,
                CallCommand::Answer {
                    request_id: "answer".into(),
                    call_id: "offered".into(),
                    expected_revision: 1,
                    camera_enabled: None,
                    muted: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            result(&mut owner, "answer").await.0,
            CallCommandStatus::Accepted
        );
        let attempt = next_attempt(&mut attempts).await;
        attempt.sink.ending().await.unwrap();
        let view = state(&mut owner, CallState::Ending).await;
        if owner_also_hangs_up {
            service
                .command(
                    &owner.client_id,
                    CallCommand::Hangup {
                        request_id: "hangup".into(),
                        call_id: "offered".into(),
                        expected_revision: view.revision,
                    },
                )
                .await
                .unwrap();
            assert_eq!(
                result(&mut owner, "hangup").await.0,
                CallCommandStatus::Accepted
            );
        }
        admit_and_end(&service, attempt, &mut owner).await;
    }
}

// A cancel before the actor is ending also shows `Ending`, but `Uncertain` is
// what then makes the service stop the call.
#[tokio::test]
async fn admission_handled_after_the_owner_cancelled_is_still_uncertain() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend));
    let mut owner = ready(&service, "a", "owner").await;
    let (call_id, attempt) = pending_dial(&service, &mut attempts, &mut owner).await;
    let view = state(&mut owner, CallState::Dialing).await;
    cancel(&service, &mut owner, call_id, view.revision).await;
    admit(&service, attempt).await;
    assert_eq!(
        states(&mut owner),
        [CallState::Ending, CallState::Uncertain]
    );
}
