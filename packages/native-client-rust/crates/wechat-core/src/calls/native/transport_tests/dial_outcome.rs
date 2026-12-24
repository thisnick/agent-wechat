use super::*;
use std::sync::mpsc;

// Park an already submitted LiveSync before admitting the local hangup or
// releasing a duration-limit check. This fixes the order of events without
// relying on a scheduler delay.
pub(super) struct PendingRoster {
    polled: oneshot::Sender<()>,
    status: mpsc::Receiver<u64>,
}

impl PendingRoster {
    pub(super) fn reply(self) -> Result<Vec<u8>> {
        let _ = self.polled.send(());
        let status = self.status.recv_timeout(Duration::from_secs(30))?;
        Ok(dial_sync_reply(3, status))
    }
}

pub(super) enum End {
    Local,
    Peer(u64),
    Both(u64),
    DurationLimit,
    MediaFailureAtDurationLimit,
    DisconnectAtDurationLimit,
}

impl End {
    fn pre_parks_joined_sync(&self) -> bool {
        matches!(
            self,
            Self::DurationLimit
                | Self::MediaFailureAtDurationLimit
                | Self::DisconnectAtDurationLimit
        )
    }

    pub(super) async fn finish(
        self,
        f: &DialFixture,
        owner: &mut Option<ControlConnection>,
        call_id: String,
        revision: u32,
        pre_parked: Option<(oneshot::Receiver<()>, mpsc::Sender<u64>)>,
    ) {
        if let Some((ready, send)) = pre_parked {
            let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
            tokio::time::timeout(Duration::from_secs(30), ready)
                .await
                .unwrap()
                .unwrap();
            let wait_until = Instant::now() + Duration::from_secs(30);
            while !worker.duration_limit_due()
                || (matches!(self, Self::MediaFailureAtDurationLimit)
                    && !worker.media_stop.load(Ordering::Acquire))
            {
                assert!(
                    Instant::now() < wait_until,
                    "duration/media condition did not fire"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(!worker.stop.load(Ordering::Acquire));
            if !matches!(self, Self::MediaFailureAtDurationLimit) {
                assert!(!worker.media_stop.load(Ordering::Acquire));
            }
            if matches!(self, Self::DisconnectAtDurationLimit) {
                // Drop the owner receiver without calling disconnect() so sink.is_current()
                // turns false before maintenance sets worker.stop, then release the held
                // LiveSync so run_control reaches the duration-limit branch directly.
                owner.take();
            }
            send.send(1).unwrap();
            return;
        }
        let owner_id = owner.as_ref().unwrap().client_id.clone();
        let pending = if let Self::Peer(code) | Self::Both(code) = self {
            let (polled, ready) = oneshot::channel();
            let (send, status) = mpsc::channel();
            *f.host.pending_roster.lock().unwrap() = Some(PendingRoster { polled, status });
            tokio::time::timeout(Duration::from_secs(30), ready)
                .await
                .unwrap()
                .unwrap();
            Some((send, code))
        } else {
            None
        };
        if !matches!(self, Self::Peer(_)) {
            f.service
                .command(
                    &owner_id,
                    CallCommand::Hangup {
                        request_id: "hangup-preconnect".into(),
                        call_id,
                        expected_revision: revision,
                    },
                )
                .await
                .unwrap();
        }
        if let Some((send, code)) = pending {
            send.send(code).unwrap();
        }
    }
}

pub(super) async fn connected_dial(end: End, expected_failure: u64) {
    connected_dial_with_timeouts(end, expected_failure, None, None, false).await;
}

async fn connected_dial_with_timeouts(
    end: End,
    expected_failure: u64,
    max_duration: Option<Duration>,
    peer_idle_timeout: Option<Duration>,
    expect_media_error: bool,
) {
    let relay = spawn_synthetic_relay(Duration::from_millis(20));
    let f = DialFixture::with_relay_and_timeouts(
        2,
        false,
        Some(relay.endpoint),
        Some((relay.checkins.clone(), 2)),
        Duration::from_secs(600),
        max_duration,
        peer_idle_timeout,
    );
    // For duration-limit scenarios, install PendingRoster before Dial so the
    // first joined LiveSync parks right after media starts and setup/connect
    // cannot race max_duration under CPU load.
    let pre_parked = if end.pre_parks_joined_sync() {
        let (polled, ready) = oneshot::channel();
        let (send, status) = mpsc::channel();
        *f.host.pending_roster.lock().unwrap() = Some(PendingRoster { polled, status });
        Some((ready, send))
    } else {
        None
    };
    let mut owner = f
        .service
        .connect("one", "preconnect-owner", true)
        .await
        .unwrap();
    let owner_id = owner.client_id.clone();
    f.service
        .command(
            &owner_id,
            CallCommand::Ready {
                request_id: "ready".into(),
                ready: true,
                format: CallAudioFormat::default(),
                video: None,
                scope: None,
            },
        )
        .await
        .unwrap();
    loop {
        if let CallEvent::CommandResult { status, .. } = owner.events.recv().await.unwrap() {
            assert_eq!(status, CallCommandStatus::Accepted);
            break;
        }
    }
    f.service
        .command(
            &owner_id,
            CallCommand::Dial {
                request_id: "dial-preconnect".into(),
                target: CallTarget::Direct {
                    contact_id: PEER.into(),
                },
                call_type: CallType::Voice,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    let (call_id, revision) = tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(event) = owner.events.recv().await {
            if let CallEvent::State { call } = event {
                if call.state == CallState::Connected {
                    return (call.call_id, call.revision);
                }
                assert!(
                    !matches!(call.state, CallState::Ended | CallState::Uncertain),
                    "call ended before connected: {:?}",
                    call.state
                );
            }
        }
        panic!("closed before connected");
    })
    .await
    .unwrap();
    assert_eq!(*f.host.checkins_at_answer.lock().unwrap(), Some(2));
    // Reusing the pre-connected relay must not perform a second check-in after Join.
    assert_eq!(relay.checkins.load(Ordering::Acquire), 2);
    let end_call_id = call_id.clone();
    let disconnect_end = matches!(end, End::DisconnectAtDurationLimit);
    let mut owner = Some(owner);
    end.finish(&f, &mut owner, call_id, revision, pre_parked)
        .await;
    if disconnect_end {
        let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(30), worker.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(outcome, BackendOutcome::Ended));
    } else {
        let owner = owner.as_mut().unwrap();
        tokio::time::timeout(Duration::from_secs(30), async {
            while let Some(event) = owner.events.recv().await {
                if let CallEvent::State { call } = event {
                    if call.state == CallState::Ended {
                        let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
                        assert!(matches!(
                            worker.wait().await.unwrap(),
                            BackendOutcome::Ended
                        ));
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();
    }
    drop(relay);
    assert_eq!(
        f.host.exit_failures.lock().unwrap().as_slice(),
        [expected_failure]
    );
    let media_error = f
        .core
        .store
        .runtime("one", &format!("call-media-error:{end_call_id}"))
        .unwrap();
    assert_eq!(media_error.is_some(), expect_media_error);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_poll_wait_stops_when_duration_deadline_expires() {
    let f = Fixture::new(Hold::BeforeHandoff).await;
    let transport = f.transport.clone();
    let waiting = tokio::task::spawn_blocking(move || {
        transport.wait_for_direct_sync::<Vec<u8>>(std::future::pending())
    });
    // Arm a far-future deadline before joined_commands_ready is set to prove
    // live_sync_interrupt neither fires early nor requires media to be ready.
    f.transport
        .worker
        .arm_duration_deadline(Instant::now() + Duration::from_secs(60));
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert!(!waiting.is_finished());
    f.transport.worker.arm_duration_deadline(Instant::now());
    let result = tokio::time::timeout(Duration::from_secs(10), waiting)
        .await
        .unwrap()
        .unwrap();
    assert!(result.unwrap_err().is::<CallLiveSyncInterrupted>());
    assert!(f.records().is_empty());
}

#[tokio::test]
async fn caller_reports_success_only_for_peer_departure() {
    connected_dial(End::Peer(4), 0).await;
    connected_dial(End::Peer(5), 1).await;
}

#[tokio::test]
async fn simultaneous_hangup_reports_success() {
    connected_dial(End::Both(4), 0).await;
    connected_dial(End::Both(5), 1).await;
}

#[tokio::test]
async fn duration_limit_ends_caller_normally_without_talk_fail() {
    connected_dial_with_timeouts(
        End::DurationLimit,
        0,
        Some(Duration::from_millis(250)),
        None,
        false,
    )
    .await;
}

#[tokio::test]
async fn caller_media_failure_still_reports_talk_fail_at_duration_limit() {
    // Peer idle expires while the joined LiveSync is parked until both media
    // failure and the duration limit are reached, verifying talk_fail = 1.
    connected_dial_with_timeouts(
        End::MediaFailureAtDurationLimit,
        1,
        Some(Duration::from_millis(250)),
        Some(Duration::from_secs(1)),
        true,
    )
    .await;
}

#[tokio::test]
async fn caller_owner_disconnect_at_duration_limit_still_reports_talk_fail() {
    // Hold the first joined LiveSync past max_duration and close the owner
    // receiver without calling disconnect(), so run_control reaches the
    // duration-limit branch directly and relies on sink.is_current() for talk_fail = 1.
    connected_dial_with_timeouts(
        End::DisconnectAtDurationLimit,
        1,
        Some(Duration::from_millis(250)),
        None,
        false,
    )
    .await;
}
