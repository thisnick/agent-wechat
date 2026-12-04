use super::*;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, Notify};

struct Attempt {
    request: BackendRequest,
    sink: BackendSink,
    reply: oneshot::Sender<Result<BackendOutcome>>,
}
type SubmittedVideo = (CallVideoCodec, u16, u64, Vec<u8>);

struct FakeBackend {
    conference_enabled: AtomicBool,
    video_enabled: AtomicBool,
    invited: Arc<Mutex<Vec<Vec<String>>>>,
    authorities: Arc<Mutex<BTreeMap<String, AccountAuthority>>>,
    attempts: mpsc::UnboundedSender<Attempt>,
    sinks: Mutex<BTreeMap<String, BackendSink>>,
    submitted_pcm: Arc<Mutex<Vec<Vec<i16>>>>,
    submitted_video: Arc<Mutex<Vec<SubmittedVideo>>>,
    camera_updates: Arc<Mutex<Vec<(CallIdentity, bool)>>>,
    watch_updates: Arc<Mutex<Vec<VideoWatch>>>,
    keyframe_requests: Arc<Mutex<Vec<(CallIdentity, u32)>>>,
    cleared: Arc<Mutex<Vec<(CallIdentity, u32)>>>,
    cleared_video: Arc<Mutex<Vec<(CallIdentity, u32)>>>,
    held_audio: Mutex<Option<oneshot::Receiver<()>>>,
    audio_started: Arc<Notify>,
    stopped: Arc<Mutex<Vec<CallIdentity>>>,
    stop_outcome: Mutex<BackendOutcome>,
}
impl FakeBackend {
    fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<Attempt>) {
        let (attempts, incoming) = mpsc::unbounded_channel();
        let authorities = ["a", "b"]
            .into_iter()
            .map(|id| (id.into(), auth(id, "generation1")))
            .collect();
        (
            Arc::new(Self {
                conference_enabled: AtomicBool::new(false),
                video_enabled: AtomicBool::new(false),
                invited: Arc::new(Mutex::new(Vec::new())),
                authorities: Arc::new(Mutex::new(authorities)),
                attempts,
                sinks: Mutex::new(BTreeMap::new()),
                submitted_pcm: Arc::new(Mutex::new(Vec::new())),
                submitted_video: Arc::new(Mutex::new(Vec::new())),
                camera_updates: Arc::new(Mutex::new(Vec::new())),
                watch_updates: Arc::new(Mutex::new(Vec::new())),
                keyframe_requests: Arc::new(Mutex::new(Vec::new())),
                cleared: Arc::new(Mutex::new(Vec::new())),
                cleared_video: Arc::new(Mutex::new(Vec::new())),
                held_audio: Mutex::new(None),
                audio_started: Arc::new(Notify::new()),
                stopped: Arc::new(Mutex::new(Vec::new())),
                stop_outcome: Mutex::new(BackendOutcome::Ended),
            }),
            incoming,
        )
    }
}
impl CallBackend for FakeBackend {
    fn invite(
        &self,
        request: BackendInviteRequest,
    ) -> BackendFuture<Result<Vec<CallInvitationResult>>> {
        let enabled = self.conference_enabled.load(Ordering::Acquire);
        let invited = self.invited.clone();
        Box::pin(async move {
            if !enabled {
                return Err(error(CallErrorCode::Unsupported));
            }
            invited.lock().unwrap().push(request.contacts.clone());
            Ok(request
                .contacts
                .into_iter()
                .map(|contact_id| {
                    let rejected = contact_id == "blocked";
                    CallInvitationResult {
                        contact_id,
                        status: if rejected {
                            CallInvitationStatus::Rejected
                        } else {
                            CallInvitationStatus::Submitted
                        },
                        service_code: Some(if rejected { 5 } else { 0 }),
                        verification_required: false,
                    }
                })
                .collect())
        })
    }
    fn authority(&self, account: &str) -> Option<AccountAuthority> {
        self.authorities.lock().unwrap().get(account).cloned()
    }
    fn capabilities(&self, account: &str) -> CallCapabilities {
        let video = self.video_enabled.load(Ordering::Acquire);
        CallCapabilities {
            direct_audio: self.authority(account).is_some(),
            direct_video: video && self.authority(account).is_some(),
            conference_create: self.conference_enabled.load(Ordering::Acquire),
            conference_invite: self.conference_enabled.load(Ordering::Acquire),
            conference_video: video && self.conference_enabled.load(Ordering::Acquire),
            ..CallCapabilities::default()
        }
    }
    fn submit(
        &self,
        request: BackendRequest,
        sink: BackendSink,
    ) -> BackendFuture<Result<BackendOutcome>> {
        let (reply, result) = oneshot::channel();
        self.sinks
            .lock()
            .unwrap()
            .insert(request.ticket.call_id().into(), sink.clone());
        self.attempts
            .send(Attempt {
                request,
                sink,
                reply,
            })
            .unwrap_or_else(|_| panic!("test receiver must remain alive"));
        Box::pin(async {
            result
                .await
                .unwrap_or_else(|_| Err(error(CallErrorCode::OutcomeUnknown)))
        })
    }
    fn send_audio(&self, request: BackendAudioRequest) -> BackendFuture<Result<()>> {
        let sink = self
            .sinks
            .lock()
            .unwrap()
            .get(request.identity.call_id())
            .cloned();
        let submitted = self.submitted_pcm.clone();
        let authorities = self.authorities.clone();
        let held = self.held_audio.lock().unwrap().take();
        let started = self.audio_started.clone();
        Box::pin(async move {
            if let Some(held) = held {
                started.notify_one();
                let _ = held.await;
            }
            if !request.is_current() {
                return Err(error(CallErrorCode::Stale));
            }
            if let Some(sink) = &sink {
                let expected = sink.ticket.authority();
                if authorities.lock().unwrap().get(&expected.account_id) != Some(expected) {
                    return Err(error(CallErrorCode::Stale));
                }
            }
            submitted.lock().unwrap().push(request.samples.clone());
            Ok(())
        })
    }
    fn clear_audio(&self, identity: CallIdentity, generation: u32) -> BackendFuture<Result<()>> {
        self.cleared.lock().unwrap().push((identity, generation));
        Box::pin(async { Ok(()) })
    }
    fn clear_video(&self, identity: CallIdentity, generation: u32) -> BackendFuture<Result<()>> {
        self.cleared_video
            .lock()
            .unwrap()
            .push((identity, generation));
        Box::pin(async { Ok(()) })
    }
    fn set_camera(&self, identity: CallIdentity, enabled: bool) -> BackendFuture<Result<()>> {
        self.camera_updates
            .lock()
            .unwrap()
            .push((identity, enabled));
        Box::pin(async { Ok(()) })
    }
    fn set_video_watch(
        &self,
        _identity: CallIdentity,
        watch: VideoWatch,
    ) -> BackendFuture<Result<()>> {
        self.watch_updates.lock().unwrap().push(watch);
        Box::pin(async { Ok(()) })
    }
    fn send_video(&self, request: BackendVideoRequest) -> BackendFuture<Result<()>> {
        if !request.is_current() {
            return Box::pin(async { Err(error(CallErrorCode::Stale)) });
        }
        self.submitted_video.lock().unwrap().push((
            request.codec,
            request.flags,
            request.timestamp_micros,
            request.payload,
        ));
        Box::pin(async { Ok(()) })
    }
    fn request_video_keyframe(
        &self,
        identity: CallIdentity,
        track_id: u32,
    ) -> BackendFuture<Result<()>> {
        self.keyframe_requests
            .lock()
            .unwrap()
            .push((identity, track_id));
        Box::pin(async { Ok(()) })
    }
    fn stop(&self, identity: CallIdentity) -> BackendFuture<Result<BackendOutcome>> {
        self.stopped.lock().unwrap().push(identity);
        let outcome = *self.stop_outcome.lock().unwrap();
        Box::pin(async move { Ok(outcome) })
    }
    fn close_local(
        &self,
        _: CallIdentity,
        _: wechat_store::CallLocalEndReason,
    ) -> BackendFuture<Result<()>> {
        // This policy fixture has no actor or remote request to keep running.
        Box::pin(async { Ok(()) })
    }
}
fn auth(account: &str, generation: &str) -> AccountAuthority {
    AccountAuthority {
        account_id: account.into(),
        generation: generation.into(),
    }
}
fn dial(request: &str) -> CallCommand {
    CallCommand::Dial {
        request_id: request.into(),
        target: CallTarget::Direct {
            contact_id: "synthetic-contact".into(),
        },
        call_type: CallType::Voice,
        camera_enabled: None,
        muted: None,
    }
}
async fn next_attempt(receiver: &mut mpsc::UnboundedReceiver<Attempt>) -> Attempt {
    tokio::time::timeout(Duration::from_secs(1), receiver.recv())
        .await
        .expect("backend dispatch deadline")
        .expect("backend receiver")
}
async fn result(
    connection: &mut ControlConnection,
    request: &str,
) -> (
    CallCommandStatus,
    Option<String>,
    Option<String>,
    Option<CallErrorCode>,
) {
    tokio::time::timeout(Duration::from_secs(1), async {
        while let Some(event) = connection.events.recv().await {
            if let CallEvent::CommandResult {
                request_id,
                status,
                call_id,
                owner_token,
                code,
            } = event
            {
                if request_id == request {
                    return (status, call_id, owner_token, code);
                }
            }
        }
        panic!("control connection closed before result");
    })
    .await
    .expect("command result deadline")
}
async fn state(connection: &mut ControlConnection, expected: CallState) -> CallView {
    tokio::time::timeout(Duration::from_secs(1), async {
        while let Some(event) = connection.events.recv().await {
            if let CallEvent::State { call } = event {
                if call.state == expected {
                    return call;
                }
            }
        }
        panic!("control connection closed before state");
    })
    .await
    .expect("call state deadline")
}
async fn ready(service: &Arc<CallService>, account: &str, principal: &str) -> ControlConnection {
    let mut connection = service.connect(account, principal, true).await.unwrap();
    assert!(matches!(
        connection.events.recv().await,
        Some(CallEvent::Hello { .. })
    ));
    service
        .command(
            &connection.client_id,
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
    assert_eq!(
        result(&mut connection, "ready").await.0,
        CallCommandStatus::Accepted
    );
    connection
}
async fn connected_call(
    service: &Arc<CallService>,
    attempts: &mut mpsc::UnboundedReceiver<Attempt>,
    connection: &mut ControlConnection,
) -> (BackendSink, String, String) {
    service
        .command(&connection.client_id, dial("dial"))
        .await
        .unwrap();
    let (_, id, token, _) = result(connection, "dial").await;
    let attempt = next_attempt(attempts).await;
    let Attempt { sink, reply, .. } = attempt;
    reply
        .send(Ok(BackendOutcome::Connected))
        .unwrap_or_else(|_| panic!("active operation"));
    state(connection, CallState::Connected).await;
    (sink, id.unwrap(), token.unwrap())
}

#[tokio::test]
async fn slow_media_reader_retains_recent_audio_and_call_ownership() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend));
    let mut owner = ready(&service, "a", "owner").await;
    let (sink, call, token) = connected_call(&service, &mut attempts, &mut owner).await;
    let mut media = service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .unwrap();

    let overflow = 4;
    let sent = MEDIA_RECEIVE_CAPACITY + overflow;
    for sequence in 0..sent {
        sink.audio(&[sequence as i16; 320]).await.unwrap();
    }
    assert_eq!(media.frames.pending_frames(), MEDIA_RECEIVE_CAPACITY);
    assert!(matches!(
        media.frames.recv_frame().await,
        Err(broadcast::error::RecvError::Lagged(frames)) if frames == overflow as u64
    ));
    let format = AudioFormat::new(16000, 1, 20).unwrap();
    for sequence in overflow..sent {
        let bytes = media.frames.try_recv().unwrap();
        let frame = MediaFrame::decode(&bytes, format).unwrap();
        assert_eq!(frame.header.sequence, sequence as u64);
        assert_eq!(frame.header.timestamp_micros, sequence as u64 * 20_000);
        assert_eq!(frame.samples().next(), Some(sequence as i16));
    }
    assert_eq!(media.frames.pending_frames(), 0);
    assert!(service.media_delivery_allowed(&media.id).await.unwrap());
    service.validate_control(&owner.client_id).await.unwrap();

    sink.audio(&[123; 320]).await.unwrap();
    let bytes = media.frames.try_recv().unwrap();
    let frame = MediaFrame::decode(&bytes, format).unwrap();
    assert_eq!(frame.header.sequence, sent as u64);
    assert_eq!(frame.samples().next(), Some(123));

    // Losing the actual receiver still revokes the control owner.
    drop(media.frames);
    sink.audio(&[123; 320]).await.unwrap();
    assert!(service.validate_control(&owner.client_id).await.is_err());
}

#[tokio::test]
async fn mute_interrupts_queued_audio_once_and_sends_silence_in_the_new_generation() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = ready(&service, "a", "owner").await;
    let (sink, call, token) = connected_call(&service, &mut attempts, &mut owner).await;
    let mut observer = service.connect("a", "observer", false).await.unwrap();
    let mut other = service.connect("b", "other", false).await.unwrap();
    assert!(matches!(
        observer.events.recv().await.unwrap(),
        CallEvent::Hello { .. }
    ));
    assert!(matches!(
        other.events.recv().await.unwrap(),
        CallEvent::Hello {
            current_call: None,
            ..
        }
    ));
    for muted in [false, true, false] {
        sink.peer_microphone(muted).await.unwrap();
        for connection in [&mut owner, &mut observer] {
            let event = tokio::time::timeout(Duration::from_secs(1), connection.events.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(event, CallEvent::Control {
                call_id, participant_id, control: CallControl::Microphone { muted: value }
            } if call_id == call && participant_id == "synthetic-contact" && value == muted));
        }
        assert!(other.events.try_recv().is_err());
        let snapshot = service.current("a", "observer").await.unwrap();
        let control = &snapshot.current_call.unwrap().controls[0];
        assert_eq!(control.participant_id, "synthetic-contact");
        assert_eq!(control.control, CallControl::Microphone { muted });
        sink.peer_microphone(muted).await.unwrap();
        assert!(owner.events.try_recv().is_err());
        assert!(observer.events.try_recv().is_err());
    }
    let mut late = service.connect("a", "late observer", false).await.unwrap();
    let CallEvent::Hello {
        current_call: Some(view),
        ..
    } = late.events.recv().await.unwrap()
    else {
        panic!("Current controls must be included for a late observer")
    };
    assert_eq!(
        view.controls[0].control,
        CallControl::Microphone { muted: false }
    );
    assert!(!view.owned_by_this_client);
    let mut media = service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .unwrap();
    sink.audio(&[100; 320]).await.unwrap();
    let received = media.frames.recv().await.unwrap();
    let before = MediaFrame::decode(&received, AudioFormat::new(16000, 1, 20).unwrap()).unwrap();
    assert_eq!((before.header.generation, before.header.sequence), (1, 0));
    let (release, held) = oneshot::channel();
    *backend.held_audio.lock().unwrap() = Some(held);
    let format = AudioFormat::new(16000, 1, 20).unwrap();
    let bytes = frame::encode_pcm(
        MediaHeader {
            track_id: 1,
            generation: 1,
            sequence: 0,
            timestamp_micros: 0,
        },
        format,
        &[1234; 320],
    )
    .unwrap();
    let sender = service.clone();
    let id = media.id.clone();
    let sending = tokio::spawn(async move { sender.media_frame(&id, &bytes).await });
    tokio::time::timeout(Duration::from_secs(1), backend.audio_started.notified())
        .await
        .unwrap();
    for request in ["mute-one", "mute-again"] {
        service
            .command(
                &owner.client_id,
                CallCommand::Mute {
                    request_id: request.into(),
                    call_id: call.clone(),
                    muted: true,
                },
            )
            .await
            .unwrap();
    }
    assert_eq!(backend.cleared.lock().unwrap().len(), 1);
    release.send(()).unwrap();
    sending.await.unwrap().unwrap();
    assert!(backend.submitted_pcm.lock().unwrap().is_empty());
    let bytes = frame::encode_pcm(
        MediaHeader {
            track_id: 1,
            generation: 2,
            sequence: 0,
            timestamp_micros: 0,
        },
        format,
        &[1234; 320],
    )
    .unwrap();
    service.media_frame(&media.id, &bytes).await.unwrap();
    assert_eq!(
        backend.submitted_pcm.lock().unwrap().as_slice(),
        &[vec![0; 320]]
    );

    service
        .command(
            &owner.client_id,
            CallCommand::ClearAudio {
                request_id: "clear-muted".into(),
                call_id: call.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(backend.cleared.lock().unwrap().len(), 2);
    sink.audio(&[200; 320]).await.unwrap();
    let received = media.frames.recv().await.unwrap();
    let after = MediaFrame::decode(&received, format).unwrap();
    assert_eq!(
        (
            after.header.generation,
            after.header.sequence,
            after.header.timestamp_micros
        ),
        (1, 1, 20_000)
    );
    // Old TX generation is dropped without revoking the owner or rewinding RX.
    service.media_frame(&media.id, &bytes).await.unwrap();
    assert_eq!(backend.submitted_pcm.lock().unwrap().len(), 1);
    service.validate_media(&media.id).await.unwrap();
    sink.ended().await.unwrap();
    assert!(sink.peer_microphone(true).await.is_err());
}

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

#[tokio::test]
async fn slow_owner_control_reader_is_disconnected_and_queued_media_is_not_authorized() {
    let (backend, mut attempts) = FakeBackend::new();
    *backend.stop_outcome.lock().unwrap() = BackendOutcome::Uncertain;
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = ready(&service, "a", "owner").await;
    let (sink, call, token) = connected_call(&service, &mut attempts, &mut owner).await;
    let mut media = service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .unwrap();
    sink.audio(&[0; 320]).await.unwrap();
    for index in 0..40 {
        if service
            .command(
                &owner.client_id,
                CallCommand::Ready {
                    request_id: format!("unread-{index}"),
                    ready: true,
                    format: CallAudioFormat::default(),
                    video: None,
                    scope: None,
                },
            )
            .await
            .is_err()
        {
            break;
        }
    }
    assert!(service.validate_control(&owner.client_id).await.is_err());
    assert!(service.validate_media(&media.id).await.is_err());
    // Revoking the owner closes the queue immediately. No retained frame may
    // escape on the old attachment, even before its API writer revalidates.
    assert!(media.frames.recv().await.is_none());
    assert!(sink.audio(&[0; 320]).await.is_err());

    service.disconnect(&owner.client_id).await;
    for _ in 0..100 {
        if !service
            .current("b", "observer")
            .await
            .unwrap()
            .availability
            .busy
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        !service
            .current("b", "observer")
            .await
            .unwrap()
            .availability
            .busy
    );
    assert_eq!(backend.stopped.lock().unwrap().len(), 1);
    service.disconnect(&owner.client_id).await;
    service.current("a", "owner").await.unwrap();
    assert_eq!(backend.stopped.lock().unwrap().len(), 1);
    assert!(sink.ended().await.is_err());

    // A fresh controller can own a new call. Graceful shutdown stops it once
    // and a late callback cannot recreate a session in this daemon.
    let mut next_owner = ready(&service, "a", "next owner").await;
    let (next_sink, _, _) = connected_call(&service, &mut attempts, &mut next_owner).await;
    service.shutdown().await;
    service.shutdown().await;
    assert_eq!(backend.stopped.lock().unwrap().len(), 2);
    assert!(
        !service
            .current("a", "observer")
            .await
            .unwrap()
            .availability
            .busy
    );
    assert!(service.connect("a", "new", false).await.is_err());
    assert!(next_sink.connected().await.is_err());
}

#[tokio::test]
async fn hangup_fences_queued_audio_before_the_remote_stop_result() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = ready(&service, "a", "owner").await;
    let (sink, call, token) = connected_call(&service, &mut attempts, &mut owner).await;
    let mut media = service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .unwrap();
    sink.audio(&[123; 320]).await.unwrap();
    let (release, held) = oneshot::channel();
    *backend.held_audio.lock().unwrap() = Some(held);
    let bytes = frame::encode_pcm(
        MediaHeader {
            track_id: 1,
            generation: 1,
            sequence: 0,
            timestamp_micros: 0,
        },
        AudioFormat::new(16000, 1, 20).unwrap(),
        &[1000; 320],
    )
    .unwrap();
    let sender_service = service.clone();
    let media_id = media.id.clone();
    let sending = tokio::spawn(async move { sender_service.media_frame(&media_id, &bytes).await });
    tokio::time::timeout(Duration::from_secs(1), backend.audio_started.notified())
        .await
        .unwrap();
    service
        .command(
            &owner.client_id,
            CallCommand::Hangup {
                request_id: "hangup".into(),
                call_id: call.clone(),
                expected_revision: 2,
            },
        )
        .await
        .unwrap();
    let stopping = next_attempt(&mut attempts).await;
    assert_eq!(stopping.request.ticket.operation(), Operation::Hangup);
    // A queued receive frame remains owned but is no longer deliverable. The
    // existing attachment stays live until the backend confirms terminal state.
    assert!(media.frames.try_recv().is_ok());
    assert!(!service.media_delivery_allowed(&media.id).await.unwrap());
    service.validate_media(&media.id).await.unwrap();
    service.validate_control(&owner.client_id).await.unwrap();
    assert!(service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .is_err());
    let late = frame::encode_pcm(
        MediaHeader {
            track_id: 1,
            generation: 1,
            sequence: 1,
            timestamp_micros: 20_000,
        },
        AudioFormat::new(16000, 1, 20).unwrap(),
        &[2000; 320],
    )
    .unwrap();
    service.media_frame(&media.id, &late).await.unwrap();
    assert!(backend.submitted_pcm.lock().unwrap().is_empty());
    assert!(sink.audio(&[456; 320]).await.is_err());
    release.send(()).unwrap();
    sending.await.unwrap().unwrap();
    assert!(backend.submitted_pcm.lock().unwrap().is_empty());
    service.validate_media(&media.id).await.unwrap();
    assert!(
        service
            .current("a", "observer")
            .await
            .unwrap()
            .availability
            .busy
    );
    assert!(backend.stopped.lock().unwrap().is_empty());
    stopping
        .reply
        .send(Ok(BackendOutcome::Ended))
        .unwrap_or_else(|_| panic!("active stop"));
    state(&mut owner, CallState::Ended).await;
    assert!(service.validate_media(&media.id).await.is_err());
}

#[tokio::test]
async fn ending_transport_still_rejects_foreign_frames_and_revoked_authority() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = ready(&service, "a", "owner").await;
    let (_, call, token) = connected_call(&service, &mut attempts, &mut owner).await;
    let media = service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .unwrap();
    service
        .command(
            &owner.client_id,
            CallCommand::Hangup {
                request_id: "held-hangup".into(),
                call_id: call,
                expected_revision: 2,
            },
        )
        .await
        .unwrap();
    let stop = next_attempt(&mut attempts).await;
    let format = AudioFormat::new(16000, 1, 20).unwrap();
    for (track_id, generation) in [(2, 1), (1, 2)] {
        let bytes = frame::encode_pcm(
            MediaHeader {
                track_id,
                generation,
                sequence: 0,
                timestamp_micros: 0,
            },
            format,
            &[1; 320],
        )
        .unwrap();
        assert!(service.media_frame(&media.id, &bytes).await.is_err());
    }
    service.validate_media(&media.id).await.unwrap();
    backend
        .authorities
        .lock()
        .unwrap()
        .insert("a".into(), auth("a", "replacement"));
    assert!(service.validate_media(&media.id).await.is_err());
    assert!(service.media_delivery_allowed(&media.id).await.is_err());
    assert!(service.validate_control(&owner.client_id).await.is_err());
    assert!(backend.submitted_pcm.lock().unwrap().is_empty());
    drop(stop);
}

#[tokio::test]
async fn pcm_sent_while_a_call_is_ending_never_fills_the_output_queue() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = ready(&service, "a", "owner").await;
    let (_, call, token) = connected_call(&service, &mut attempts, &mut owner).await;
    let media = service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .unwrap();
    service.start_media_audio(&media.id, 1, 1).await.unwrap();
    service
        .command(
            &owner.client_id,
            CallCommand::Hangup {
                request_id: "held-hangup".into(),
                call_id: call,
                expected_revision: 2,
            },
        )
        .await
        .unwrap();
    let stop = next_attempt(&mut attempts).await;
    // Over 16 seconds of audio, twice what the queue holds.
    for _ in 0..8 {
        let pending = service
            .submit_pcm(&media.id, 1, 1, &[0; frame::MAX_AUDIO_PAYLOAD_BYTES])
            .await
            .unwrap();
        assert_eq!(pending, 0);
    }
    assert!(service
        .submit_pcm(&media.id, 1, 2, &[0; 640])
        .await
        .is_err());
    service.validate_media(&media.id).await.unwrap();
    service.validate_control(&owner.client_id).await.unwrap();
    assert!(backend.submitted_pcm.lock().unwrap().is_empty());
    drop(stop);
}

#[tokio::test]
async fn recovered_unknown_calls_block_all_accounts_without_fabricating_an_owner_or_sending() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend.clone()));
    service.recover_unknown("a", "old-a").unwrap();
    service.recover_unknown("b", "old-b").unwrap();
    service.recover_unknown("a", "old-a").unwrap();
    let mut client = service.connect("a", "observer", true).await.unwrap();
    assert!(matches!(
        client.events.recv().await,
        Some(CallEvent::Hello {
            availability: CallsAvailability {
                busy: true,
                owned_by_this_client: false
            },
            current_offer: None,
            current_call: None,
            ..
        })
    ));
    assert!(matches!(
        client.events.recv().await,
        Some(CallEvent::Error {
            code: CallErrorCode::OutcomeUnknown
        })
    ));
    service
        .command(
            &client.client_id,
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
    result(&mut client, "ready").await;
    service
        .command(&client.client_id, dial("blocked"))
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "blocked").await.3,
        Some(CallErrorCode::Busy)
    );
    assert!(matches!(
        service
            .offer(
                auth("a", "generation1"),
                "new".into(),
                "synthetic-contact".into(),
                Duration::from_secs(1)
            )
            .await,
        Err(CallServiceError(CallErrorCode::Busy))
    ));
    assert!(
        service
            .current("b", "observer")
            .await
            .unwrap()
            .availability
            .busy
    );
    assert_eq!(service.lock().unwrap().recovered_unknown.len(), 2);
    assert!(attempts.try_recv().is_err());
    assert!(backend.stopped.lock().unwrap().is_empty());
}

#[tokio::test]
async fn explicit_reject_guard_is_pending_ticket_bound_and_stops_on_owner_loss_or_replacement() {
    for revoke in [false, true] {
        let (backend, mut attempts) = FakeBackend::new();
        let service = Arc::new(CallService::new(backend.clone()));
        let owner = ready(&service, "a", "owner").await;
        service
            .offer(
                auth("a", "generation1"),
                "reused-id".into(),
                "peer".into(),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        service
            .command(
                &owner.client_id,
                CallCommand::Reject {
                    request_id: "reject".into(),
                    call_id: "reused-id".into(),
                    expected_revision: 1,
                },
            )
            .await
            .unwrap();
        let rejecting = next_attempt(&mut attempts).await;
        assert!(!rejecting.sink.is_current());
        assert!(rejecting.sink.is_terminal_current());
        if revoke {
            backend
                .authorities
                .lock()
                .unwrap()
                .insert("a".into(), auth("a", "replacement"));
            assert!(!rejecting.sink.is_terminal_current());
            continue;
        }
        service.disconnect(&owner.client_id).await;
        assert!(!rejecting.sink.is_terminal_current());
        rejecting
            .reply
            .send(Ok(BackendOutcome::Ended))
            .unwrap_or_else(|_| panic!("reject receiver"));
        for _ in 0..100 {
            if !service
                .current("a", "fixture")
                .await
                .unwrap()
                .availability
                .busy
            {
                break;
            }
            tokio::task::yield_now().await;
        }
        let mut next = ready(&service, "a", "new-owner").await;
        service
            .offer(
                auth("a", "generation1"),
                "reused-id".into(),
                "peer".into(),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        service
            .command(
                &next.client_id,
                CallCommand::Reject {
                    request_id: "new-reject".into(),
                    call_id: "reused-id".into(),
                    expected_revision: 1,
                },
            )
            .await
            .unwrap();
        let newer = next_attempt(&mut attempts).await;
        assert!(newer.sink.is_terminal_current());
        assert!(!rejecting.sink.is_terminal_current());
        newer
            .reply
            .send(Ok(BackendOutcome::Ended))
            .unwrap_or_else(|_| panic!("new reject receiver"));
        state(&mut next, CallState::Ended).await;
    }
}

#[tokio::test]
async fn track_controls_precede_pcm_and_retired_generations_cannot_return() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend));
    let mut owner = ready(&service, "a", "owner").await;
    let (sink, call, token) = connected_call(&service, &mut attempts, &mut owner).await;
    let mut media = service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .unwrap();
    let track = |generation| CallTrack::Audio {
        id: 3,
        generation,
        direction: CallTrackDirection::Receive,
        format: CallAudioFormat::default(),
        participant_id: Some("participant-a".into()),
    };
    sink.receive_tracks(vec![track(1)]).await.unwrap();
    sink.track_audio(
        MediaHeader {
            track_id: 3,
            generation: 1,
            sequence: 0,
            timestamp_micros: 100_000,
        },
        &[123; 320],
    )
    .await
    .unwrap();
    assert!(matches!(
        media.frames.recv_delivery().await.unwrap(),
        MediaDelivery::Control(CallEvent::TrackRemoved { track_id: 2, .. })
    ));
    assert!(matches!(
        media.frames.recv_delivery().await.unwrap(),
        MediaDelivery::Control(CallEvent::TrackAdded {
            track: CallTrack::Audio {
                id: 3,
                generation: 1,
                ..
            },
            ..
        })
    ));
    assert!(matches!(
        media.frames.recv_delivery().await.unwrap(),
        MediaDelivery::Audio(_)
    ));
    sink.track_audio(
        MediaHeader {
            track_id: 3,
            generation: 1,
            sequence: 1,
            timestamp_micros: 120_000,
        },
        &[456; 320],
    )
    .await
    .unwrap();
    sink.receive_tracks(vec![]).await.unwrap();
    assert_eq!(media.frames.pending_frames(), 0);
    assert!(matches!(
        media.frames.recv_delivery().await.unwrap(),
        MediaDelivery::Control(CallEvent::TrackRemoved {
            track_id: 3,
            generation: 1,
            ..
        })
    ));
    assert!(sink.receive_tracks(vec![track(1)]).await.is_err());
    assert!(sink
        .track_audio(
            MediaHeader {
                track_id: 3,
                generation: 1,
                sequence: 2,
                timestamp_micros: 140_000
            },
            &[789; 320]
        )
        .await
        .is_err());
    service.validate_media(&media.id).await.unwrap();
    sink.receive_tracks(vec![track(2)]).await.unwrap();
    assert!(matches!(
        media.frames.recv_delivery().await.unwrap(),
        MediaDelivery::Control(CallEvent::TrackAdded {
            track: CallTrack::Audio {
                id: 3,
                generation: 2,
                ..
            },
            ..
        })
    ));
    service.validate_control(&owner.client_id).await.unwrap();
}

#[tokio::test]
async fn participant_microphone_and_departure_are_separate_ordered_updates() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend));
    let mut owner = ready(&service, "a", "owner").await;
    let (sink, _, _) = connected_call(&service, &mut attempts, &mut owner).await;
    let participant = |microphone_enabled| CallParticipant {
        participant_id: "participant-a".into(),
        contact_id: "contact-a".into(),
        membership: CallMembership::Joined,
        status: None,
        microphone_enabled,
        camera_enabled: None,
    };
    sink.participants(vec![participant(None)]).await.unwrap();
    sink.participants(vec![participant(Some(false))])
        .await
        .unwrap();
    let mut departed = participant(None);
    departed.membership = CallMembership::Left;
    sink.participants(vec![departed.clone()]).await.unwrap();
    sink.participants(vec![departed]).await.unwrap();
    sink.participants(vec![participant(Some(true))])
        .await
        .unwrap();
    let mut updates = Vec::new();
    while let Ok(event) = owner.events.try_recv() {
        if let CallEvent::ParticipantUpdated {
            revision,
            participant,
            ..
        } = event
        {
            updates.push((revision, participant));
        }
    }
    assert_eq!(updates.len(), 4);
    assert!(updates.windows(2).all(|pair| pair[0].0 < pair[1].0));
    assert_eq!(updates[1].1.membership, CallMembership::Joined);
    assert_eq!(updates[1].1.microphone_enabled, Some(false));
    assert_eq!(updates[2].1.membership, CallMembership::Left);
    assert_eq!(updates[2].1.microphone_enabled, None);
    assert_eq!(updates[3].1.membership, CallMembership::Joined);
    assert_eq!(updates[3].1.microphone_enabled, Some(true));
    let departed = serde_json::to_value(&updates[2].1).unwrap();
    assert_eq!(departed["membership"], "left");
    assert!(departed.get("microphoneEnabled").is_none());
}

#[tokio::test]
async fn leave_survives_roster_revisions_and_repeated_requests_submit_only_once() {
    for racing_roster in [false, true] {
        let (backend, mut attempts) = FakeBackend::new();
        let service = Arc::new(CallService::new(backend));
        let mut owner = ready(&service, "a", "owner").await;
        let (sink, call, _) = connected_call(&service, &mut attempts, &mut owner).await;
        let observed = service
            .current("a", "owner")
            .await
            .unwrap()
            .current_call
            .unwrap();
        sink.participants(vec![CallParticipant {
            participant_id: "p-a".into(),
            contact_id: "contact-a".into(),
            membership: CallMembership::Joined,
            status: None,
            microphone_enabled: Some(false),
            camera_enabled: None,
        }])
        .await
        .unwrap();
        sink.participants(vec![]).await.unwrap();
        let newer = service
            .current("a", "owner")
            .await
            .unwrap()
            .current_call
            .unwrap();
        assert!(newer.revision > observed.revision);
        service
            .command(
                &owner.client_id,
                CallCommand::Hangup {
                    request_id: "leave".into(),
                    call_id: call.clone(),
                    expected_revision: if racing_roster {
                        observed.revision
                    } else {
                        newer.revision
                    },
                },
            )
            .await
            .unwrap();
        assert_eq!(
            result(&mut owner, "leave").await.0,
            CallCommandStatus::Accepted
        );
        let stopping = next_attempt(&mut attempts).await;
        assert_eq!(stopping.request.ticket.operation(), Operation::Hangup);
        let ending = service
            .current("a", "owner")
            .await
            .unwrap()
            .current_call
            .unwrap();
        assert!(ending.revision > newer.revision);
        service
            .command(
                &owner.client_id,
                CallCommand::Hangup {
                    request_id: "leave-again".into(),
                    call_id: call,
                    expected_revision: observed.revision,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            result(&mut owner, "leave-again").await.0,
            CallCommandStatus::Accepted
        );
        assert!(matches!(
            attempts.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        stopping
            .reply
            .send(Ok(BackendOutcome::Ended))
            .unwrap_or_else(|_| panic!("active stopping operation"));
        state(&mut owner, CallState::Ended).await;
    }
}

#[tokio::test]
async fn conference_creation_and_later_invitation_keep_admission_outcomes_separate_from_membership()
{
    let (backend, mut attempts) = FakeBackend::new();
    backend.conference_enabled.store(true, Ordering::Release);
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = ready(&service, "a", "owner").await;
    service
        .command(
            &owner.client_id,
            CallCommand::Dial {
                request_id: "create".into(),
                target: CallTarget::Conference {
                    group_id: "test@chatroom".into(),
                    invitees: vec!["contact-a".into()],
                },
                call_type: CallType::Voice,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    let (_, call, _, _) = result(&mut owner, "create").await;
    let call = call.unwrap();
    let attempt = next_attempt(&mut attempts).await;
    assert_eq!(attempt.request.peer_id, "test@chatroom");
    assert_eq!(
        attempt.request.conference_invitees,
        Some(vec!["contact-a".into()])
    );
    assert!(attempt.request.conference_invitation.is_none());
    attempt
        .reply
        .send(Ok(BackendOutcome::Connected))
        .unwrap_or_else(|_| panic!("active create"));
    state(&mut owner, CallState::Connected).await;
    let invite = CallCommand::Invite {
        request_id: "invite".into(),
        call_id: call.clone(),
        contact_ids: vec!["contact-b".into(), "blocked".into()],
    };
    service
        .command(&owner.client_id, invite.clone())
        .await
        .unwrap();
    assert_eq!(
        result(&mut owner, "invite").await.0,
        CallCommandStatus::Accepted
    );
    let results = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let event = owner
                .events
                .recv()
                .await
                .expect("invitation owner remains connected");
            if let CallEvent::InvitationResult {
                request_id,
                results,
                ..
            } = event
            {
                if request_id == "invite" {
                    break results;
                }
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(results[0].status, CallInvitationStatus::Submitted);
    assert_eq!(results[1].status, CallInvitationStatus::Rejected);
    assert!(service
        .current("a", "owner")
        .await
        .unwrap()
        .current_call
        .unwrap()
        .participants
        .is_empty());
    service.command(&owner.client_id, invite).await.unwrap();
    assert_eq!(
        result(&mut owner, "invite").await.0,
        CallCommandStatus::Replayed
    );
    assert_eq!(backend.invited.lock().unwrap().len(), 1);
}

#[tokio::test]
#[expect(clippy::too_many_lines)]
async fn video_negotiation_camera_control_and_binary_frames_work_independently_of_audio() {
    let (backend, mut attempts) = FakeBackend::new();
    backend.video_enabled.store(true, Ordering::Release);
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = service.connect("a", "owner", true).await.unwrap();
    let Some(CallEvent::Hello {
        protocol_version,
        capabilities,
        ..
    }) = owner.events.recv().await
    else {
        panic!("expected hello");
    };
    assert_eq!(protocol_version, CALL_PROTOCOL_VERSION);
    assert!(capabilities.direct_video);
    let host_caps = wechat_calls::video_codec::probe_video_capabilities();
    let can_transcode_h264_to_h265 = host_caps.can_transcode(
        wechat_calls::video_codec::VideoCodec::H264,
        wechat_calls::video_codec::VideoCodec::H265,
    );
    let send_codecs = if can_transcode_h264_to_h265 {
        vec![CallVideoCodec::H264, CallVideoCodec::Jpeg]
    } else {
        vec![CallVideoCodec::H265, CallVideoCodec::H264]
    };
    let expected_send_codec = if can_transcode_h264_to_h265 {
        CallVideoCodec::H264
    } else {
        CallVideoCodec::H265
    };
    let expected_send_mode = if can_transcode_h264_to_h265 {
        CallVideoMode::Transcoded
    } else {
        CallVideoMode::Passthrough
    };
    service
        .command(
            &owner.client_id,
            CallCommand::Ready {
                request_id: "ready-video".into(),
                ready: true,
                format: CallAudioFormat::default(),
                video: Some(CallVideoCapabilities {
                    send_codecs,
                    receive_codecs: vec![CallVideoCodec::H265, CallVideoCodec::Jpeg],
                    max_width: None,
                    max_height: None,
                    max_fps: None,
                }),
                scope: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut owner, "ready-video").await.0,
        CallCommandStatus::Accepted
    );
    service
        .command(
            &owner.client_id,
            CallCommand::Dial {
                request_id: "dial-video".into(),
                target: CallTarget::Direct {
                    contact_id: "synthetic-contact".into(),
                },
                call_type: CallType::Video,
                camera_enabled: Some(true),
                muted: None,
            },
        )
        .await
        .unwrap();
    let (_, call, token, _) = result(&mut owner, "dial-video").await;
    let call = call.unwrap();
    let token = token.unwrap();
    let attempt = next_attempt(&mut attempts).await;
    assert_eq!(attempt.request.call_type, CallType::Video);
    assert!(attempt.request.camera_enabled);
    let sink = attempt.sink.clone();
    attempt
        .reply
        .send(Ok(BackendOutcome::Connected))
        .unwrap_or_else(|_| panic!("active operation"));
    state(&mut owner, CallState::Connected).await;
    let mut media = service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .unwrap();
    let CallEvent::MediaReady {
        send_tracks,
        receive_tracks,
        ..
    } = &media.ready
    else {
        panic!("expected media.ready");
    };
    assert!(send_tracks.iter().any(|track| matches!(
        track,
        CallTrack::Video {
            id,
            generation: 1,
            format: CallVideoFormat {
                codec,
                mode,
                ..
            },
            ..
        } if *id == VIDEO_SEND_TRACK_ID && *codec == expected_send_codec && *mode == expected_send_mode
    )));
    assert!(receive_tracks.iter().any(|track| matches!(
        track,
        CallTrack::Video {
            id,
            generation: 1,
            format: CallVideoFormat {
                codec: CallVideoCodec::H265,
                mode: CallVideoMode::Passthrough,
                ..
            },
            ..
        } if *id == VIDEO_RECEIVE_TRACK_BASE
    )));
    // Peer microphone and peer camera controls coexist independently.
    sink.peer_microphone(true).await.unwrap();
    sink.peer_camera(false).await.unwrap();
    let controls = service
        .current("a", "owner")
        .await
        .unwrap()
        .current_call
        .unwrap()
        .controls;
    assert_eq!(controls.len(), 2);
    assert!(controls
        .iter()
        .any(|c| c.control == CallControl::Microphone { muted: true }));
    assert!(controls
        .iter()
        .any(|c| c.control == CallControl::Camera { enabled: false }));
    // Start video send track and submit one H.264 keyframe.
    service
        .start_media_track(&media.id, VIDEO_SEND_TRACK_ID, 1)
        .await
        .unwrap();
    service
        .submit_video(
            &media.id,
            VIDEO_SEND_TRACK_ID,
            1,
            frame::MediaPayloadKind::from_video_codec(expected_send_codec),
            frame::FLAG_KEYFRAME,
            40_000,
            &[0, 0, 0, 1, 0x65, 0xaa],
        )
        .await
        .unwrap();
    assert_eq!(backend.submitted_video.lock().unwrap().len(), 1);
    // Receive a peer video frame and a peer keyframe request.
    sink.video_frame(
        VIDEO_RECEIVE_TRACK_BASE,
        1,
        CallVideoCodec::H265,
        frame::FLAG_KEYFRAME | frame::FLAG_CODEC_CONFIG,
        0,
        80_000,
        &[0, 0, 0, 1, 0x26, 0x01],
    )
    .await
    .unwrap();
    sink.peer_keyframe_requested().await.unwrap();
    let mut saw_keyframe_req = false;
    let mut saw_video = false;
    for _ in 0..4 {
        match media.frames.recv_delivery().await.unwrap() {
            MediaDelivery::Control(CallEvent::VideoKeyframeRequested { track_id, .. })
                if track_id == VIDEO_SEND_TRACK_ID =>
            {
                saw_keyframe_req = true;
            }
            MediaDelivery::Audio(frame) => {
                let wire = frame::WireMediaFrame::decode(&frame.bytes).unwrap();
                assert_eq!(wire.kind, frame::MediaPayloadKind::H265AnnexB);
                assert_eq!(wire.header.track_id, VIDEO_RECEIVE_TRACK_BASE);
                assert_eq!(wire.flags, frame::FLAG_KEYFRAME | frame::FLAG_CODEC_CONFIG);
                saw_video = true;
            }
            _ => {}
        }
        if saw_keyframe_req && saw_video {
            break;
        }
    }
    assert!(saw_keyframe_req && saw_video);
    // Client requests keyframe from peer video track.
    service
        .request_video_keyframe(&media.id, VIDEO_RECEIVE_TRACK_BASE)
        .await
        .unwrap();
    assert_eq!(backend.keyframe_requests.lock().unwrap().len(), 1);
    // Watching: one track off, then all on; the backend gets the whole setting each time.
    for (request_id, enabled, track_id, expected) in [
        ("watch-off", false, Some(VIDEO_RECEIVE_TRACK_BASE), None),
        ("watch-on", true, None, None),
        (
            "watch-audio",
            false,
            Some(AUDIO_RECEIVE_TRACK_BASE),
            Some(CallErrorCode::InvalidRequest),
        ),
        (
            "watch-gone",
            false,
            Some(VIDEO_RECEIVE_TRACK_BASE + 99),
            Some(CallErrorCode::Stale),
        ),
    ] {
        service
            .command(
                &owner.client_id,
                CallCommand::Watch {
                    request_id: request_id.into(),
                    call_id: call.clone(),
                    enabled,
                    track_id,
                },
            )
            .await
            .unwrap();
        assert_eq!(result(&mut owner, request_id).await.3, expected);
        if expected.is_none() {
            for _ in 0..50 {
                if backend
                    .watch_updates
                    .lock()
                    .unwrap()
                    .last()
                    .is_some_and(|watch| watch.watches(VIDEO_RECEIVE_TRACK_BASE) == enabled)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
            let updates = backend.watch_updates.lock().unwrap();
            let latest = updates.last().unwrap();
            assert_eq!(latest.watches(VIDEO_RECEIVE_TRACK_BASE), enabled);
            assert!(latest.watches(VIDEO_RECEIVE_TRACK_BASE + 1));
        }
    }
    assert_eq!(backend.watch_updates.lock().unwrap().len(), 2);
    // Toggle camera off bumps video send track generation to 2 without bumping audio.
    service
        .command(
            &owner.client_id,
            CallCommand::Camera {
                request_id: "cam-off".into(),
                call_id: call.clone(),
                enabled: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut owner, "cam-off").await.0,
        CallCommandStatus::Accepted
    );
    for _ in 0..50 {
        if !backend.camera_updates.lock().unwrap().is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(backend.camera_updates.lock().unwrap().len(), 1);
    assert!(!backend.camera_updates.lock().unwrap()[0].1);
    assert_eq!(
        service
            .video_send_track(&media.id)
            .await
            .unwrap()
            .unwrap()
            .0,
        2
    );
    assert_eq!(service.media_generation(&media.id).await.unwrap(), 1);
    // Superseded track.start (gen 1 when current is 2) is absorbed cleanly without failing.
    service
        .start_media_track(&media.id, VIDEO_SEND_TRACK_ID, 1)
        .await
        .unwrap();
    // Stale keyframe request for a removed receive video track is a benign no-op,
    // while non-video track IDs still fail with InvalidRequest.
    service
        .request_video_keyframe(&media.id, VIDEO_RECEIVE_TRACK_BASE + 99)
        .await
        .unwrap();
    assert_eq!(
        service
            .request_video_keyframe(&media.id, AUDIO_RECEIVE_TRACK_BASE)
            .await
            .unwrap_err()
            .0,
        CallErrorCode::InvalidRequest
    );
}

#[tokio::test]
#[expect(clippy::too_many_lines)]
async fn attach_media_replays_pre_attach_video_gop_and_requests_keyframe_on_gap() {
    let (backend, mut attempts) = FakeBackend::new();
    backend.video_enabled.store(true, Ordering::Release);
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = service.connect("a", "owner", true).await.unwrap();
    let _ = owner.events.recv().await.unwrap();
    service
        .command(
            &owner.client_id,
            CallCommand::Ready {
                request_id: "ready-pre-attach".into(),
                ready: true,
                format: CallAudioFormat::default(),
                video: Some(CallVideoCapabilities {
                    send_codecs: vec![CallVideoCodec::H265],
                    receive_codecs: vec![CallVideoCodec::H265],
                    max_width: Some(640),
                    max_height: Some(480),
                    max_fps: Some(15),
                }),
                scope: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut owner, "ready-pre-attach").await.0,
        CallCommandStatus::Accepted
    );
    service
        .command(
            &owner.client_id,
            CallCommand::Dial {
                request_id: "dial-pre-attach".into(),
                target: CallTarget::Direct {
                    contact_id: "peer".into(),
                },
                call_type: CallType::Video,
                camera_enabled: Some(false),
                muted: None,
            },
        )
        .await
        .unwrap();
    let (_, call, token, _) = result(&mut owner, "dial-pre-attach").await;
    let call = call.unwrap();
    let token = token.unwrap();
    let attempt = next_attempt(&mut attempts).await;
    let sink = attempt.sink.clone();
    attempt
        .reply
        .send(Ok(BackendOutcome::Connected))
        .unwrap_or_else(|_| panic!("active operation"));
    state(&mut owner, CallState::Connected).await;

    // While nobody watches, no frame is kept for the socket that attaches later, not even one
    // that was on its way.
    for (request_id, enabled) in [("unwatch", false), ("watch", true)] {
        sink.video_frame(
            VIDEO_RECEIVE_TRACK_BASE,
            1,
            CallVideoCodec::H265,
            frame::FLAG_KEYFRAME | frame::FLAG_CODEC_CONFIG,
            0,
            0,
            &[0, 0, 0, 1, 0x26, 0x01],
        )
        .await
        .unwrap();
        let cached = || {
            let state = service.lock().unwrap();
            state.call.as_ref().unwrap().cached_video_gops.len()
        };
        // The first frame is kept, the second comes while watching is off.
        assert_eq!(cached(), usize::from(!enabled));
        service
            .command(
                &owner.client_id,
                CallCommand::Watch {
                    request_id: request_id.into(),
                    call_id: call.clone(),
                    enabled,
                    track_id: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            result(&mut owner, request_id).await.0,
            CallCommandStatus::Accepted
        );
        assert_eq!(cached(), 0);
    }

    // Deliver IDR + two P-frames BEFORE attach_media runs.
    sink.video_frame(
        VIDEO_RECEIVE_TRACK_BASE,
        1,
        CallVideoCodec::H265,
        frame::FLAG_KEYFRAME | frame::FLAG_CODEC_CONFIG,
        0,
        0,
        &[0, 0, 0, 1, 0x26, 0x01],
    )
    .await
    .unwrap();
    sink.video_frame(
        VIDEO_RECEIVE_TRACK_BASE,
        1,
        CallVideoCodec::H265,
        0,
        1,
        66_000,
        &[0, 0, 0, 1, 0x02, 0x01],
    )
    .await
    .unwrap();
    sink.video_frame(
        VIDEO_RECEIVE_TRACK_BASE,
        1,
        CallVideoCodec::H265,
        0,
        2,
        132_000,
        &[0, 0, 0, 1, 0x02, 0x02],
    )
    .await
    .unwrap();

    // Attaching media replays the contiguous pre-attach GOP without requesting an extra keyframe.
    let mut media = service
        .attach_media("a", "owner", &call, &owner.client_id, &token)
        .await
        .unwrap();
    assert!(backend.keyframe_requests.lock().unwrap().is_empty());
    let mut replayed = Vec::new();
    for _ in 0..3 {
        let MediaDelivery::Audio(raw) = media.frames.recv_delivery().await.unwrap() else {
            panic!("expected replayed video frame");
        };
        let wire = frame::WireMediaFrame::decode(&raw.bytes).unwrap();
        replayed.push((wire.header.sequence, wire.flags));
    }
    assert_eq!(
        replayed,
        vec![
            (0, frame::FLAG_KEYFRAME | frame::FLAG_CODEC_CONFIG),
            (1, 0),
            (2, 0),
        ]
    );

    // Separate connected call: overflow the cached GOP past MAX_CACHED_VIDEO_GOP_FRAMES before attach.
    let (backend2, mut attempts2) = FakeBackend::new();
    backend2.video_enabled.store(true, Ordering::Release);
    let service2 = Arc::new(CallService::new(backend2.clone()));
    let mut owner2 = service2.connect("a", "owner", true).await.unwrap();
    let _ = owner2.events.recv().await.unwrap();
    service2
        .command(
            &owner2.client_id,
            CallCommand::Ready {
                request_id: "ready-pre-attach-2".into(),
                ready: true,
                format: CallAudioFormat::default(),
                video: Some(CallVideoCapabilities {
                    send_codecs: vec![CallVideoCodec::H265],
                    receive_codecs: vec![CallVideoCodec::H265],
                    max_width: Some(640),
                    max_height: Some(480),
                    max_fps: Some(15),
                }),
                scope: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut owner2, "ready-pre-attach-2").await.0,
        CallCommandStatus::Accepted
    );
    service2
        .command(
            &owner2.client_id,
            CallCommand::Dial {
                request_id: "dial-pre-attach-2".into(),
                target: CallTarget::Direct {
                    contact_id: "peer".into(),
                },
                call_type: CallType::Video,
                camera_enabled: Some(false),
                muted: None,
            },
        )
        .await
        .unwrap();
    let (_, call2, token2, _) = result(&mut owner2, "dial-pre-attach-2").await;
    let call2 = call2.unwrap();
    let token2 = token2.unwrap();
    let attempt2 = next_attempt(&mut attempts2).await;
    let sink2 = attempt2.sink.clone();
    attempt2
        .reply
        .send(Ok(BackendOutcome::Connected))
        .unwrap_or_else(|_| panic!("active operation"));
    state(&mut owner2, CallState::Connected).await;
    sink2
        .video_frame(
            VIDEO_RECEIVE_TRACK_BASE,
            1,
            CallVideoCodec::H265,
            frame::FLAG_KEYFRAME | frame::FLAG_CODEC_CONFIG,
            0,
            0,
            &[0, 0, 0, 1, 0x26, 0x01],
        )
        .await
        .unwrap();
    for seq in 1..=(MAX_CACHED_VIDEO_GOP_FRAMES as u64 + 5) {
        sink2
            .video_frame(
                VIDEO_RECEIVE_TRACK_BASE,
                1,
                CallVideoCodec::H265,
                0,
                seq,
                seq * 66_000,
                &[0, 0, 0, 1, 0x02, 0x03],
            )
            .await
            .unwrap();
    }
    let media2 = service2
        .attach_media("a", "owner", &call2, &owner2.client_id, &token2)
        .await
        .unwrap();
    // Truncated GOP is NOT replayed; instead a keyframe is immediately requested.
    assert_eq!(media2.frames.pending_frames(), 0);
    assert_eq!(backend2.keyframe_requests.lock().unwrap().len(), 1);
    assert_eq!(
        backend2.keyframe_requests.lock().unwrap()[0].1,
        VIDEO_RECEIVE_TRACK_BASE
    );
}

#[tokio::test]
async fn direct_call_peer_status_emits_deduplicated_events_without_mutating_call_view() {
    let (backend, mut attempts) = FakeBackend::new();
    let service = Arc::new(CallService::new(backend));
    let mut owner = ready(&service, "a", "owner").await;
    let mut observer = service.connect("a", "observer", true).await.unwrap();
    let _ = observer.events.recv().await;

    service
        .command(&owner.client_id, dial("dial-peer-status"))
        .await
        .unwrap();
    let (status, call_id, _, _) = result(&mut owner, "dial-peer-status").await;
    assert_eq!(status, CallCommandStatus::Accepted);
    let call_id = call_id.unwrap();
    let attempt = next_attempt(&mut attempts).await;

    // Emit acknowledged (3), repeat 3 (deduplicated), then joined (1), then left (4).
    attempt.sink.peer_status(3).await.unwrap();
    attempt.sink.peer_status(3).await.unwrap();
    attempt.sink.peer_status(1).await.unwrap();
    attempt.sink.peer_status(4).await.unwrap();

    async fn collect_peer_statuses(
        events: &mut tokio::sync::mpsc::Receiver<CallEvent>,
    ) -> Vec<(String, String, u32, CallParticipantStatusKind)> {
        let mut seen = Vec::new();
        while seen.len() < 3 {
            match tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap()
                .unwrap()
            {
                CallEvent::PeerStatus {
                    call_id: id,
                    participant_id,
                    status,
                } => seen.push((id, participant_id, status.code, status.kind)),
                _ => continue,
            }
        }
        seen
    }

    let owner_seen = collect_peer_statuses(&mut owner.events).await;
    let observer_seen = collect_peer_statuses(&mut observer.events).await;
    let expected = vec![
        (
            call_id.clone(),
            "synthetic-contact".into(),
            3,
            CallParticipantStatusKind::Acknowledged,
        ),
        (
            call_id.clone(),
            "synthetic-contact".into(),
            1,
            CallParticipantStatusKind::Joined,
        ),
        (
            call_id.clone(),
            "synthetic-contact".into(),
            4,
            CallParticipantStatusKind::Left,
        ),
    ];
    assert_eq!(owner_seen, expected);
    assert_eq!(observer_seen, expected);

    // CallView remains unchanged (no new serialized fields added).
    let snap = service.current("a", "observer").await.unwrap();
    let view_json = serde_json::to_value(snap.current_call.unwrap()).unwrap();
    assert!(view_json.get("peerStatus").is_none());
}

#[test]
fn video_watch_keeps_single_tracks_apart_from_the_rest() {
    let mut watch = VideoWatch::default();
    assert!(watch.watches(1) && watch.watches(2));
    watch.set(Some(1), false);
    assert!(!watch.watches(1) && watch.watches(2));
    watch.set(Some(1), true);
    assert_eq!(watch, VideoWatch::default());
    // Off for all, on for one; later tracks are off too.
    watch.set(Some(2), false);
    watch.set(None, false);
    watch.set(Some(1), true);
    assert!(watch.watches(1) && !watch.watches(2) && !watch.watches(3));
    watch.set(None, true);
    assert_eq!(watch, VideoWatch::default());
}

#[tokio::test]
async fn clear_video_drops_queued_synced_frames_keeps_camera_on_and_requests_keyframe() {
    let (backend, mut attempts) = FakeBackend::new();
    backend.video_enabled.store(true, Ordering::Release);
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = service.connect("a", "owner", true).await.unwrap();
    let _ = owner.events.recv().await;
    service
        .command(
            &owner.client_id,
            CallCommand::Ready {
                request_id: "r-sync".into(),
                ready: true,
                scope: None,
                format: CallService::format(),
                video: Some(CallVideoCapabilities {
                    send_codecs: vec![CallVideoCodec::H265],
                    receive_codecs: vec![CallVideoCodec::H265],
                    max_width: Some(640),
                    max_height: Some(480),
                    max_fps: Some(15),
                }),
            },
        )
        .await
        .unwrap();
    let _ = result(&mut owner, "r-sync").await;
    service
        .command(
            &owner.client_id,
            CallCommand::Dial {
                request_id: "d-sync".into(),
                call_type: CallType::Video,
                target: CallTarget::Direct {
                    contact_id: "peer-1".into(),
                },
                camera_enabled: Some(true),
                muted: None,
            },
        )
        .await
        .unwrap();
    let (status, call_id, owner_token, _) = result(&mut owner, "d-sync").await;
    assert_eq!(status, CallCommandStatus::Accepted);
    let call_id = call_id.unwrap();
    let token = owner_token.unwrap();
    let attempt = next_attempt(&mut attempts).await;
    attempt.sink.connected().await.unwrap();
    let mut media = service
        .attach_media_with_options(
            "a",
            "owner",
            &call_id,
            &owner.client_id,
            &token,
            CALL_PROTOCOL_VERSION,
            Some(MediaSyncConfig {
                mode: CallMediaSyncMode::SharedClock,
                max_skew: Duration::from_millis(400),
            }),
        )
        .await
        .unwrap();
    service
        .start_media_track(&media.id, AUDIO_SEND_TRACK_ID, 1)
        .await
        .unwrap();
    service
        .start_media_track(&media.id, VIDEO_SEND_TRACK_ID, 1)
        .await
        .unwrap();

    // Push a 1.0s burst of future video frames (pts = 0ms..933ms) alongside audio pts=0.
    service
        .submit_pcm_at(&media.id, AUDIO_SEND_TRACK_ID, 1, 0, &[0u8; 640])
        .await
        .unwrap();
    for i in 0u64..15 {
        service
            .submit_video(
                &media.id,
                VIDEO_SEND_TRACK_ID,
                1,
                frame::MediaPayloadKind::H265AnnexB,
                frame::FLAG_ROTATE_90 | if i == 0 { frame::FLAG_KEYFRAME } else { 0 },
                i * 66_667,
                &[0, 0, 0, 1, 0x26, 0x01, i as u8],
            )
            .await
            .unwrap();
    }
    // Because shared_clock paces video to match audio's wire time, the 1s burst
    // must NOT fire all 15 frames immediately.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let sent_before_clear = backend.submitted_video.lock().unwrap().len();
    assert!(
        sent_before_clear <= 2,
        "expected synced video burst to be held in pacer, got {sent_before_clear} frames sent immediately"
    );

    // Clear video without toggling camera off.
    service
        .command(
            &owner.client_id,
            CallCommand::ClearVideo {
                request_id: "cv-sync".into(),
                call_id: call_id.clone(),
            },
        )
        .await
        .unwrap();
    let (cv_status, _, _, _) = result(&mut owner, "cv-sync").await;
    assert_eq!(cv_status, CallCommandStatus::Accepted);

    // Backend received clear_video(gen=2) and NEVER received set_camera(false).
    assert_eq!(backend.cleared_video.lock().unwrap().len(), 1);
    assert_eq!(backend.cleared_video.lock().unwrap()[0].1, 2);
    assert!(backend.camera_updates.lock().unwrap().is_empty());

    // Media socket received track.updated (gen=2, active=true) and video.keyframe_requested(gen=2).
    let mut saw_track_updated = false;
    let mut saw_kf_req = false;
    for _ in 0..4 {
        let Ok(Ok(delivery)) =
            tokio::time::timeout(Duration::from_millis(200), media.frames.recv_delivery()).await
        else {
            break;
        };
        if let MediaDelivery::Control(event) = delivery {
            match event {
                CallEvent::TrackUpdated {
                    track:
                        CallTrack::Video {
                            id: VIDEO_SEND_TRACK_ID,
                            generation: 2,
                            active: true,
                            ..
                        },
                    ..
                } => saw_track_updated = true,
                CallEvent::VideoKeyframeRequested {
                    track_id: VIDEO_SEND_TRACK_ID,
                    generation: 2,
                    ..
                } => saw_kf_req = true,
                _ => {}
            }
        }
    }
    assert!(
        saw_track_updated,
        "expected track.updated gen=2 active=true"
    );
    assert!(saw_kf_req, "expected video.keyframe_requested gen=2");

    // Wait past the original 1s burst schedule and verify no old gen=1 frames leaked out.
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(
        backend.submitted_video.lock().unwrap().len(),
        sent_before_clear,
        "old queued synced video frames must be discarded on clear_video"
    );
}

#[tokio::test]
#[expect(clippy::too_many_lines)]
async fn shared_clock_single_long_gop_overflow_drops_until_next_keyframe() {
    let (backend, mut attempts) = FakeBackend::new();
    backend.video_enabled.store(true, Ordering::Release);
    let service = Arc::new(CallService::new(backend.clone()));
    let mut owner = service
        .connect_with_protocol("a", "owner", true, CALL_PROTOCOL_VERSION)
        .await
        .unwrap();
    let _ = owner.events.recv().await.unwrap();
    service
        .command(
            &owner.client_id,
            CallCommand::Ready {
                request_id: "r-gop".into(),
                ready: true,
                scope: None,
                format: CallAudioFormat::default(),
                video: Some(CallVideoCapabilities {
                    send_codecs: vec![CallVideoCodec::H265],
                    receive_codecs: vec![CallVideoCodec::H265],
                    max_width: Some(640),
                    max_height: Some(480),
                    max_fps: Some(15),
                }),
            },
        )
        .await
        .unwrap();
    let _ = result(&mut owner, "r-gop").await;
    service
        .command(
            &owner.client_id,
            CallCommand::Dial {
                request_id: "d-gop".into(),
                call_type: CallType::Video,
                target: CallTarget::Direct {
                    contact_id: "peer-1".into(),
                },
                camera_enabled: Some(true),
                muted: None,
            },
        )
        .await
        .unwrap();
    let (status, call_id, owner_token, _) = result(&mut owner, "d-gop").await;
    assert_eq!(status, CallCommandStatus::Accepted);
    let call_id = call_id.unwrap();
    let token = owner_token.unwrap();
    let attempt = next_attempt(&mut attempts).await;
    attempt.sink.connected().await.unwrap();
    let mut media = service
        .attach_media_with_options(
            "a",
            "owner",
            &call_id,
            &owner.client_id,
            &token,
            CALL_PROTOCOL_VERSION,
            Some(MediaSyncConfig {
                mode: CallMediaSyncMode::SharedClock,
                max_skew: Duration::from_millis(400),
            }),
        )
        .await
        .unwrap();
    service
        .start_media_track(&media.id, AUDIO_SEND_TRACK_ID, 1)
        .await
        .unwrap();
    service
        .start_media_track(&media.id, VIDEO_SEND_TRACK_ID, 1)
        .await
        .unwrap();

    // Anchor at pts=0 with audio, then saturate the synced video queue with one
    // long GOP (1 keyframe + MAX_SYNCED_VIDEO_FRAMES - 1 P-frames) scheduled in
    // the future so none pop while filling.
    service
        .submit_pcm_at(&media.id, AUDIO_SEND_TRACK_ID, 1, 0, &[0u8; 640])
        .await
        .unwrap();
    for i in 0..MAX_SYNCED_VIDEO_FRAMES {
        let flags = frame::FLAG_ROTATE_90 | if i == 0 { frame::FLAG_KEYFRAME } else { 0 };
        service
            .submit_video(
                &media.id,
                VIDEO_SEND_TRACK_ID,
                1,
                frame::MediaPayloadKind::H265AnnexB,
                flags,
                120_000 + (i as u64) * 20_000,
                &[0, 0, 0, 1, 0x26, 0x01, 0x01],
            )
            .await
            .unwrap();
    }
    // Frame MAX_SYNCED_VIDEO_FRAMES (marker 0xED) overflows the single-GOP backlog.
    service
        .submit_video(
            &media.id,
            VIDEO_SEND_TRACK_ID,
            1,
            frame::MediaPayloadKind::H265AnnexB,
            frame::FLAG_ROTATE_90,
            120_000 + (MAX_SYNCED_VIDEO_FRAMES as u64) * 20_000,
            &[0, 0, 0, 1, 0x02, 0x01, 0xED],
        )
        .await
        .unwrap();

    // Wait for the pacer to release at least one queued frame so len() < MAX_SYNCED_VIDEO_FRAMES.
    let mut popped = false;
    for _ in 0..40 {
        if !backend.submitted_video.lock().unwrap().is_empty() {
            popped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(popped, "expected pacer to release at least one video frame");

    // Another P-frame (marker 0xEE) of the same truncated GOP arrives after space
    // opened up. It must still be dropped because it references the dropped 0xED frame.
    service
        .submit_video(
            &media.id,
            VIDEO_SEND_TRACK_ID,
            1,
            frame::MediaPayloadKind::H265AnnexB,
            frame::FLAG_ROTATE_90,
            120_000 + ((MAX_SYNCED_VIDEO_FRAMES + 1) as u64) * 20_000,
            &[0, 0, 0, 1, 0x02, 0x01, 0xEE],
        )
        .await
        .unwrap();

    // Trigger an audio clock re-anchor (+20 s forward jump) which advances the
    // clock epoch without starting a new video GOP. A P-frame (0xEF) arriving
    // in the new epoch must still be dropped because the overflow latch survives
    // epoch changes.
    service
        .submit_pcm_at(&media.id, AUDIO_SEND_TRACK_ID, 1, 20_000_000, &[0u8; 640])
        .await
        .unwrap();
    service
        .submit_video(
            &media.id,
            VIDEO_SEND_TRACK_ID,
            1,
            frame::MediaPayloadKind::H265AnnexB,
            frame::FLAG_ROTATE_90,
            20_020_000,
            &[0, 0, 0, 1, 0x02, 0x01, 0xEF],
        )
        .await
        .unwrap();

    // A fresh keyframe (marker 0xAA) clears the drop latch, and its following P-frame (0xBB) is admitted.
    service
        .submit_video(
            &media.id,
            VIDEO_SEND_TRACK_ID,
            1,
            frame::MediaPayloadKind::H265AnnexB,
            frame::FLAG_ROTATE_90 | frame::FLAG_KEYFRAME,
            20_080_000,
            &[0, 0, 0, 1, 0x26, 0x01, 0xAA],
        )
        .await
        .unwrap();
    service
        .submit_video(
            &media.id,
            VIDEO_SEND_TRACK_ID,
            1,
            frame::MediaPayloadKind::H265AnnexB,
            frame::FLAG_ROTATE_90,
            20_100_000,
            &[0, 0, 0, 1, 0x02, 0x01, 0xBB],
        )
        .await
        .unwrap();

    let queued_markers: Vec<u8> = {
        let state = service.lock().unwrap();
        let sync = state.media.get(&media.id).unwrap().sync.as_ref().unwrap();
        assert!(!sync.video_drop_until_keyframe);
        sync.video
            .iter()
            .map(|item| *item.request.payload.last().unwrap())
            .collect()
    };
    let sent_markers: Vec<u8> = backend
        .submitted_video
        .lock()
        .unwrap()
        .iter()
        .map(|req| *req.3.last().unwrap())
        .collect();
    assert!(
        !queued_markers.contains(&0xED) && !sent_markers.contains(&0xED),
        "overflowing tail P-frame 0xED must be dropped"
    );
    assert!(
        !queued_markers.contains(&0xEE) && !sent_markers.contains(&0xEE),
        "later P-frame 0xEE of the same truncated GOP must stay dropped after space frees"
    );
    assert!(
        !queued_markers.contains(&0xEF) && !sent_markers.contains(&0xEF),
        "P-frame 0xEF after an epoch re-anchor must stay dropped until a fresh keyframe"
    );
    assert!(
        queued_markers.contains(&0xAA) || sent_markers.contains(&0xAA),
        "subsequent keyframe 0xAA must be admitted"
    );
    assert!(
        queued_markers.contains(&0xBB) || sent_markers.contains(&0xBB),
        "P-frame 0xBB following the fresh keyframe must be admitted"
    );

    // Next, queue a fresh non-JPEG GOP without overflowing, then trigger an
    // audio re-anchor (+40 s) so the epoch purge drops those queued frames.
    // A subsequent P-frame (0xF1) must be dropped and video.keyframe_requested
    // emitted, while a new keyframe (0xCC) resumes cleanly.
    service
        .submit_pcm_at(&media.id, AUDIO_SEND_TRACK_ID, 1, 60_000_000, &[0u8; 640])
        .await
        .unwrap();
    service
        .submit_video(
            &media.id,
            VIDEO_SEND_TRACK_ID,
            1,
            frame::MediaPayloadKind::H265AnnexB,
            frame::FLAG_ROTATE_90,
            60_020_000,
            &[0, 0, 0, 1, 0x02, 0x01, 0xF1],
        )
        .await
        .unwrap();
    {
        let state = service.lock().unwrap();
        let sync = state.media.get(&media.id).unwrap().sync.as_ref().unwrap();
        assert!(
            sync.video_drop_until_keyframe,
            "epoch purge of queued non-JPEG video must latch drop-until-keyframe"
        );
        assert!(sync.video.is_empty());
    }
    service
        .submit_video(
            &media.id,
            VIDEO_SEND_TRACK_ID,
            1,
            frame::MediaPayloadKind::H265AnnexB,
            frame::FLAG_ROTATE_90 | frame::FLAG_KEYFRAME,
            60_060_000,
            &[0, 0, 0, 1, 0x26, 0x01, 0xCC],
        )
        .await
        .unwrap();
    let (kf_admitted, f1_present) = {
        let state = service.lock().unwrap();
        let sync = state.media.get(&media.id).unwrap().sync.as_ref().unwrap();
        assert!(!sync.video_drop_until_keyframe);
        let q: Vec<u8> = sync
            .video
            .iter()
            .map(|item| *item.request.payload.last().unwrap())
            .collect();
        let s: Vec<u8> = backend
            .submitted_video
            .lock()
            .unwrap()
            .iter()
            .map(|req| *req.3.last().unwrap())
            .collect();
        (
            q.contains(&0xCC) || s.contains(&0xCC),
            q.contains(&0xF1) || s.contains(&0xF1),
        )
    };
    assert!(
        !f1_present,
        "P-frame 0xF1 after epoch purge must be dropped"
    );
    assert!(
        kf_admitted,
        "fresh keyframe 0xCC after epoch purge must be admitted"
    );

    let mut saw_kf_req = false;
    while let Ok(Ok(delivery)) =
        tokio::time::timeout(Duration::from_millis(50), media.frames.recv_delivery()).await
    {
        if matches!(
            delivery,
            MediaDelivery::Control(CallEvent::VideoKeyframeRequested {
                track_id: VIDEO_SEND_TRACK_ID,
                generation: 1,
                ..
            })
        ) {
            saw_kf_req = true;
            break;
        }
    }
    assert!(
        saw_kf_req,
        "expected video.keyframe_requested when synced queue drops non-JPEG frames"
    );
}
