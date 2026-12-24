//! Regression tests for hanging up while bidirectional audio is actively streaming.
use super::{
    media_loopback::{tone, Harness, PeerScenario, OWNER_HZ},
    *,
};
use crate::calls::pcm_envelope::{self as frame, MediaHeader};
use wechat_calls::audio::AudioFormat;
use wechat_protocol::calls::audio_packet::MediaEpoch;

pub(super) fn check_exit(f: &Fixture, call_id: &str, success: bool) -> Result<()> {
    ensure!(
        !f.core.store.has_unresolved_call("one")?,
        "Synthetic call journal unresolved"
    );
    let seen = f.host.seen();
    assert_eq!(seen.iter().filter(|(_, cmd)| *cmd == Some(3380)).count(), 1);
    assert!(!seen
        .iter()
        .any(|(route, _)| matches!(route, CallHostRoute::Invite | CallHostRoute::Cancel)));
    let exits = f.host.exits.lock().unwrap();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0][2], u64::from(!success), "Exit.talk_fail");
    let records = f.core.store.call_action_records("one", call_id)?;
    assert!(records.iter().all(|record| {
        record.route != 9262
            && record.encrypted_request.is_some()
            && record.outcome == "received"
            && record.encrypted_reply.is_some()
    }));
    Ok(())
}

async fn answer_and_attach(
    h: &Harness,
) -> Result<(
    ControlConnection,
    CallOffer,
    CallView,
    crate::calls::service::MediaConnection,
    u32,
    u32,
)> {
    let f = &h.fixture;
    let service = f.core.call_service("one").unwrap();
    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;
    service
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "answer".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await?;
    let (token, call) = tokio::time::timeout(Duration::from_secs(30), async {
        let (mut token, mut connected) = (None, None);
        loop {
            match client
                .events
                .recv()
                .await
                .context("Synthetic owner closed")?
            {
                CallEvent::CommandResult {
                    request_id,
                    status,
                    owner_token,
                    ..
                } if request_id == "answer" => {
                    ensure!(status == CallCommandStatus::Accepted);
                    token = Some(owner_token.context("Missing owner token")?);
                }
                CallEvent::State { call } if call.call_id == offer.call_id => {
                    *h.owner_state.lock().unwrap() = Some(call.state);
                    if call.state == CallState::Connected {
                        connected = Some(call);
                    } else if matches!(call.state, CallState::Ended | CallState::Uncertain) {
                        bail!("Synthetic call ended before connecting: {:?}", call.state);
                    }
                }
                _ => {}
            }
            if let (Some(token), Some(call)) = (&token, &connected) {
                return Ok::<_, anyhow::Error>((token.clone(), call.clone()));
            }
        }
    })
    .await
    .context("Transport did not connect")??;
    let media = service
        .attach_media("one", "fixture", &offer.call_id, &client.client_id, &token)
        .await?;
    let CallEvent::MediaReady { send_tracks, .. } = &media.ready else {
        bail!("Missing tracks")
    };
    let Some(CallTrack::Audio {
        id: send_id,
        generation: send_generation,
        ..
    }) = send_tracks.first()
    else {
        bail!("Missing send audio track")
    };
    let (send_id, send_generation) = (*send_id, *send_generation);
    Ok((client, offer, call, media, send_id, send_generation))
}

#[derive(Clone, Copy)]
enum ActiveEnd {
    LocalHangup,
    RemoteHangup,
    DurationLimit,
    DisconnectAtDurationLimit,
}

fn spawn_tone_feeder(
    feed_service: Arc<crate::calls::service::CallService>,
    media_id: String,
    audio_format: CallAudioFormat,
    format: AudioFormat,
    send_id: u32,
    send_generation: u32,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tone = tone(format, OWNER_HZ).unwrap();
        for n in 0..80u64 {
            let raw = frame::encode_pcm(
                MediaHeader {
                    track_id: send_id,
                    generation: send_generation,
                    sequence: n,
                    timestamp_micros: n * u64::from(audio_format.frame_ms) * 1000,
                },
                format,
                &tone.next_frame().unwrap(),
            )
            .unwrap();
            if feed_service.media_frame(&media_id, &raw).await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
}

async fn run_active_stream_end(end: ActiveEnd) -> Result<()> {
    let gated_duration = matches!(
        end,
        ActiveEnd::DurationLimit | ActiveEnd::DisconnectAtDurationLimit
    );
    let max_duration = gated_duration.then_some(Duration::from_millis(250));
    let mut h =
        Harness::with_scenario_and_duration(1, PeerScenario::default(), max_duration, None)?;
    if gated_duration {
        // Park the first joined LiveSync after start_media() so setup and live
        // audio streaming cannot race max_duration under CPU load.
        h.fixture
            .host
            .hold_joined_poll
            .store(true, Ordering::Release);
    }
    let test = async {
        let f = &h.fixture;
        let service = f.core.call_service("one").unwrap();
        let joined_poll_entered = f.host.post_join_gate.entered.notified();
        let (mut client, offer, call, mut media, send_id, send_generation) =
            answer_and_attach(&h).await?;
        let audio_format = CallAudioFormat::default();
        let format = AudioFormat::new(
            audio_format.sample_rate,
            audio_format.channels,
            audio_format.frame_ms,
        )?;
        let worker = f
            .backend
            .inner
            .active
            .lock()
            .unwrap()
            .clone()
            .context("Missing active worker")?;
        let epoch = MediaEpoch {
            account_generation: nonzero64(worker.lease.authority().generation.as_bytes()),
            logout_epoch: 0,
            call_generation: nonzero64(worker.identity.call_id().as_bytes()),
            key_generation: 1,
        };
        h.peer.start.send((format, epoch))?;
        let mut feeder = Some(spawn_tone_feeder(
            service.clone(),
            media.id.clone(),
            audio_format,
            format,
            send_id,
            send_generation,
        ));
        // Wait for live peer audio frames, then end mid-stream while both sides keep sending.
        for _ in 0..4 {
            media
                .frames
                .recv()
                .await
                .context("Audio stream ended before hangup")?;
        }
        match end {
            ActiveEnd::RemoteHangup => {
                f.host.peer_end.store(4, Ordering::Release);
            }
            ActiveEnd::LocalHangup => {
                service
                    .command(
                        &client.client_id,
                        CallCommand::Hangup {
                            request_id: "end".into(),
                            call_id: call.call_id,
                            expected_revision: call.revision,
                        },
                    )
                    .await?;
                assert_eq!(
                    result(&mut client, "end").await,
                    CallCommandStatus::Accepted
                );
            }
            ActiveEnd::DurationLimit => {
                tokio::time::timeout(Duration::from_secs(30), joined_poll_entered)
                    .await
                    .context("Joined LiveSync did not park")?;
                while !worker.duration_limit_due() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                ensure!(!worker.stop.load(Ordering::Acquire));
                ensure!(!worker.media_stop.load(Ordering::Acquire));
                f.host.post_join_gate.release();
            }
            ActiveEnd::DisconnectAtDurationLimit => {
                // Stop and join both TX feeder and peer RX, and drain already-sent
                // peer frames before closing the owner receiver so neither
                // media_frame() nor deliver_pcm() runs maintenance() or errors
                // before the actor reaches exit(true).
                if let Some(handle) = feeder.take() {
                    handle.abort();
                    let _ = handle.await;
                }
                let peer_sent = h.peer.stop_and_join() as u64;
                tokio::time::timeout(Duration::from_secs(30), async {
                    while worker.metrics.rx_delivered_frames.load(Ordering::Acquire) < peer_sent {
                        tokio::time::sleep(Duration::from_millis(2)).await;
                    }
                })
                .await
                .context("In-flight peer frames did not drain before disconnect")?;
                tokio::time::timeout(Duration::from_secs(30), joined_poll_entered)
                    .await
                    .context("Joined LiveSync did not park")?;
                while !worker.duration_limit_due() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                ensure!(!worker.stop.load(Ordering::Acquire));
                ensure!(!worker.media_stop.load(Ordering::Acquire));
                drop(client);
                f.host.post_join_gate.release();
                // Wait for the actor to finish exit(true) before f.finished()
                // calls snapshot() -> maintenance() and sets worker.stop.
                let outcome = tokio::time::timeout(Duration::from_secs(30), worker.wait())
                    .await
                    .context("Incoming actor did not exit at duration limit")??;
                ensure!(matches!(outcome, BackendOutcome::Ended));
            }
        }
        f.finished().await;
        if let Some(handle) = feeder.take() {
            handle.abort();
            let _ = handle.await;
        }
        let expect_success = !matches!(end, ActiveEnd::DisconnectAtDurationLimit);
        check_exit(f, &offer.call_id, expect_success)?;
        assert!(
            f.core
                .store
                .runtime("one", &format!("call-media-error:{}", offer.call_id))?
                .is_none(),
            "Normal hangup during active audio must not record a media error"
        );
        Ok::<_, anyhow::Error>(())
    };
    let outcome = tokio::time::timeout(Duration::from_secs(45), test).await;
    if !matches!(&outcome, Ok(Ok(()))) {
        h.diagnose();
    }
    outcome.context("Active stream hangup test deadline")??;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hangup_during_active_audio_stream_reports_success_without_media_error() -> Result<()> {
    run_active_stream_end(ActiveEnd::LocalHangup).await?;
    run_active_stream_end(ActiveEnd::RemoteHangup).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duration_limit_during_active_audio_stream_reports_success_without_media_error(
) -> Result<()> {
    run_active_stream_end(ActiveEnd::DurationLimit).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn incoming_owner_disconnect_at_duration_limit_still_reports_talk_fail() -> Result<()> {
    run_active_stream_end(ActiveEnd::DisconnectAtDurationLimit).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duration_limit_after_media_failure_still_reports_talk_fail() -> Result<()> {
    let h = Harness::with_scenario_and_duration(
        1,
        PeerScenario::default(),
        Some(Duration::from_millis(250)),
        Some(Duration::from_secs(1)),
    )?;
    // Park the first joined LiveSync after start_media() so neither setup nor
    // peer_idle_timeout can race max_duration; release only once both media
    // failure and the duration limit are reached.
    h.fixture
        .host
        .hold_joined_poll
        .store(true, Ordering::Release);
    let test = async {
        let f = &h.fixture;
        let joined_poll_entered = f.host.post_join_gate.entered.notified();
        let (_client, offer, _call, mut media, _send_id, _send_generation) =
            answer_and_attach(&h).await?;
        let audio_format = CallAudioFormat::default();
        let format = AudioFormat::new(
            audio_format.sample_rate,
            audio_format.channels,
            audio_format.frame_ms,
        )?;
        let worker = f
            .backend
            .inner
            .active
            .lock()
            .unwrap()
            .clone()
            .context("Missing active worker")?;
        let epoch = MediaEpoch {
            account_generation: nonzero64(worker.lease.authority().generation.as_bytes()),
            logout_epoch: 0,
            call_generation: nonzero64(worker.identity.call_id().as_bytes()),
            key_generation: 1,
        };
        h.peer.start.send((format, epoch))?;
        for _ in 0..2 {
            media
                .frames
                .recv()
                .await
                .context("Audio stream ended before peer stop")?;
        }
        tokio::time::timeout(Duration::from_secs(30), joined_poll_entered)
            .await
            .context("Joined LiveSync did not park")?;
        // Stop the synthetic peer so the media loop hits peer_idle_timeout, and
        // wait until both media_stop and duration_limit_due are true before
        // releasing the parked LiveSync.
        h.peer.stop.store(true, Ordering::Release);
        while !worker.media_stop.load(Ordering::Acquire) || !worker.duration_limit_due() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        f.host.post_join_gate.release();
        f.finished().await;
        check_exit(f, &offer.call_id, false)?;
        assert!(
            f.core
                .store
                .runtime("one", &format!("call-media-error:{}", offer.call_id))?
                .is_some(),
            "Media failure before duration limit must record a media error"
        );
        Ok::<_, anyhow::Error>(())
    };
    let outcome = tokio::time::timeout(Duration::from_secs(45), test).await;
    if !matches!(&outcome, Ok(Ok(()))) {
        h.diagnose();
    }
    outcome.context("Media failure duration limit test deadline")??;
    Ok(())
}

#[tokio::test]
async fn incoming_duration_limit_without_media_still_reports_talk_fail() -> Result<()> {
    let f = Fixture::with_options(
        Case::Normal,
        None,
        false,
        Some(Duration::from_millis(80)),
        None,
    );
    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "answer".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await?;
    assert_eq!(
        result(&mut client, "answer").await,
        CallCommandStatus::Accepted
    );
    f.finished().await;
    check_exit(&f, &offer.call_id, false)
}
