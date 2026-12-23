//! Regression tests for hanging up while bidirectional audio is actively streaming.
use super::{
    media_loopback::{tone, Harness, PeerScenario, OWNER_HZ},
    *,
};
use crate::calls::pcm_envelope::{self as frame, MediaHeader};
use wechat_calls::audio::AudioFormat;
use wechat_protocol::calls::audio_packet::MediaEpoch;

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
    let (token, call) = tokio::time::timeout(Duration::from_secs(5), async {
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

async fn run_active_stream_end(end: ActiveEnd) -> Result<()> {
    let max_duration = matches!(
        end,
        ActiveEnd::DurationLimit | ActiveEnd::DisconnectAtDurationLimit
    )
    .then_some(Duration::from_millis(750));
    let h = Harness::with_scenario_and_duration(1, PeerScenario::default(), max_duration, None)?;
    let test = async {
        let f = &h.fixture;
        let service = f.core.call_service("one").unwrap();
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
        let media_id = media.id.clone();
        let feed_service = service.clone();
        let feeder = tokio::spawn(async move {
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
        });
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
            ActiveEnd::DurationLimit => {}
            ActiveEnd::DisconnectAtDurationLimit => {
                service.disconnect(&client.client_id).await;
            }
        }
        f.finished().await;
        feeder.abort();
        let _ = feeder.await;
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
    let outcome = tokio::time::timeout(Duration::from_secs(8), test).await;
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
        Some(Duration::from_secs(2)),
        Some(Duration::from_millis(80)),
    )?;
    let test = async {
        let f = &h.fixture;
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
        // Stop the synthetic peer so the media loop hits peer_idle_timeout before max_duration.
        h.peer.stop.store(true, Ordering::Release);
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
    let outcome = tokio::time::timeout(Duration::from_secs(8), test).await;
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
