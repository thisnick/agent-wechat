//! End-to-end incoming actor loopback tests proving voice and video calls
//! whose caller is muted (and omitted from the `Join` AV replacement list)
//! transition to `Connected`, report peer mute/camera state, and hang up cleanly.
use super::*;

/// Hand-assembled `Join` tag 9 AV snapshot (`seq = 3`) carrying only `own = 3`
/// (`status = 1`) and omitting muted `PEER_MEMBER = 7`, not produced by our encoder.
const WIRE_JOIN_AV_VOICE_OWN_3_ONLY: &[u8] = &[0x18, 0x03, 0x22, 0x04, 0x08, 0x03, 0x10, 0x01];

/// Hand-assembled `Join` tag 9 AV snapshot (`seq = 3`) for a video call carrying
/// only `own = 3` (`status = 3`: mic + camera on) and omitting `PEER_MEMBER = 7`
/// (mic and camera both off).
const WIRE_JOIN_AV_VIDEO_OWN_3_ONLY: &[u8] = &[0x18, 0x03, 0x22, 0x04, 0x08, 0x03, 0x10, 0x03];

async fn run_muted_caller_loopback(video_mode: bool, join_av: &[u8]) {
    let scenario = media_loopback::PeerScenario::default();
    let (socket, endpoint, key) = media_loopback::LocalPeer::bind(scenario).unwrap();
    let ready = ReadyMedia {
        endpoint,
        key,
        frames_per_packet: 1,
        merge_mode: false,
        ack_preconnect: false,
    };
    let f = Fixture::with_options(Case::Normal, Some(ready), video_mode, None, None);
    *f.host.join_av_override.lock().unwrap() = Some(join_av.to_vec());
    let mut peer = media_loopback::LocalPeer::spawn(socket, ready, scenario).unwrap();

    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;

    let service = f.core.call_service("one").unwrap();
    service
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "ans-muted-caller".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: video_mode.then_some(true),
                muted: Some(true),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "ans-muted-caller").await,
        CallCommandStatus::Accepted
    );

    let mut saw_connected = false;
    let mut saw_peer_muted = None;
    let mut saw_peer_camera = None;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(saw_connected
            && saw_peer_muted == Some(true)
            && (!video_mode || saw_peer_camera == Some(false)))
        {
            match client.events.recv().await.expect("control event") {
                CallEvent::State { call } if call.state == CallState::Connected => {
                    saw_connected = true;
                }
                CallEvent::State { call } if call.state == CallState::Ended => {
                    panic!("call ended before reaching Connected");
                }
                CallEvent::Control {
                    control: CallControl::Microphone { muted },
                    ..
                } => {
                    saw_peer_muted = Some(muted);
                }
                CallEvent::Control {
                    control: CallControl::Camera { enabled },
                    ..
                } => {
                    saw_peer_camera = Some(enabled);
                }
                _ => {}
            }
        }
    })
    .await
    .expect("muted caller call must reach Connected and report peer muted state");

    let cur = f.snapshot().await.current_call.expect("active call");
    service
        .command(
            &client.client_id,
            CallCommand::Hangup {
                request_id: "hangup-muted-caller".into(),
                call_id: cur.call_id,
                expected_revision: cur.revision,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "hangup-muted-caller").await,
        CallCommandStatus::Accepted
    );
    f.finished().await;
    peer.stop_and_join();

    let status = f
        .core
        .store
        .call_session_status("one", &offer.call_id)
        .unwrap()
        .expect("call session status");
    assert!(status.remote_terminal_confirmed);
}

#[tokio::test]
async fn incoming_voice_call_with_muted_omitted_caller_reaches_connected() {
    run_muted_caller_loopback(false, WIRE_JOIN_AV_VOICE_OWN_3_ONLY).await;
}

#[tokio::test]
async fn incoming_video_call_with_muted_omitted_caller_reaches_connected() {
    run_muted_caller_loopback(true, WIRE_JOIN_AV_VIDEO_OWN_3_ONLY).await;
}
