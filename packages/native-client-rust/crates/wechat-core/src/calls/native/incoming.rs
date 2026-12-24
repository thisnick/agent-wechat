//! One source-bound callee actor. The broker chooses the Answer/Reject winner;
//! this actor serializes that intent with authenticated cancellation and sync.
use super::*;
use crate::calls::notifications::{
    IncomingCancellation, IncomingControl, IncomingNotification, IncomingPreparation,
    IncomingRequest,
};
use std::sync::mpsc::RecvTimeoutError;
use wechat_calls::session::{IncomingPhase, NativeIncomingSession};
use wechat_protocol::calls::incoming::NotificationPayload;

pub(super) type PreparationReply =
    Arc<Mutex<Option<oneshot::Sender<std::result::Result<IncomingPreparation, CallServiceError>>>>>;
const FIRST_ANSWER_WINDOW: Duration = Duration::from_secs(3);

pub(super) fn supported(inner: &Inner, authority: &AccountAuthority, caller: &str) -> bool {
    !caller.is_empty()
        && caller.len() <= 128
        && !caller.chars().any(char::is_control)
        && inner.core.upgrade().is_some_and(|core| {
            core.cached_call_authority(&authority.account_id)
                .is_some_and(|lease| lease.current() && lease.authority() == authority)
        })
}

fn known_invitation(note: &IncomingNotification) -> bool {
    // Only the selected conference bytes describe the admitted operation.
    // Opaque outer-carrier fields remain in the original notification; the
    // verified ACK binds the room and our member before an offer is published.
    let Some(control) = note.control.ilink() else {
        return false;
    };
    matches!(&control.payload, NotificationPayload::Invite(invite) if invite.unknown_fields.is_empty())
        && control.conference.unknown_fields.is_empty()
}

#[expect(clippy::too_many_lines)]
pub(super) async fn prepare(
    inner: Arc<Inner>,
    request: IncomingRequest,
) -> std::result::Result<IncomingPreparation, CallServiceError> {
    if let IncomingControl::Legacy(invite) = &request.notification.control {
        let invite = invite.clone();
        return super::legacy_incoming::prepare(inner, request, invite).await;
    }
    if !known_invitation(&request.notification)
        || !supported(
            &inner,
            &request.authority,
            &request.notification.caller_username,
        )
        || !request.guard.is_current()
        || !request.notification.lease.current()
        || request.notification.lease.authority() != &request.authority
        || Instant::now() >= request.expires
    {
        return Ok(IncomingPreparation::Ignored);
    }
    let Some(core) = inner.core.upgrade() else {
        return Ok(IncomingPreparation::Ignored);
    };
    let Some(control) = request.notification.control.ilink() else {
        return Ok(IncomingPreparation::Ignored);
    };
    if !request
        .notification
        .core
        .upgrade()
        .is_some_and(|source| Arc::ptr_eq(&source, &core))
        || !matches!(control.payload, NotificationPayload::Invite(_))
    {
        return Ok(IncomingPreparation::Ignored);
    }
    let NotificationPayload::Invite(invite) = &control.payload else {
        return Ok(IncomingPreparation::Ignored);
    };
    let (Some(room), Some(room_key), Some(member)) =
        (invite.room_id, invite.room_key, invite.member_id)
    else {
        return Ok(IncomingPreparation::Ignored);
    };
    let is_video = invite.room_type == Some(1);
    let call_type = if is_video {
        CallType::Video
    } else {
        CallType::Voice
    };
    let (mailbox, commands) = Mailbox::new(room, room_key, member);
    let (audio, receive_audio) = mpsc::sync_channel(32);
    let (video, receive_video) = mpsc::sync_channel(8);
    let (video_keyframe_requests, keyframe_rx) = mpsc::sync_channel(8);
    let worker = Arc::new(Worker {
        identity: request.identity.clone(),
        peer_id: request.notification.caller_username.clone(),
        call_type,
        lease: request.notification.lease.clone(),
        account_lease: std::sync::OnceLock::new(),
        stop: AtomicBool::new(false),
        media_stop: AtomicBool::new(false),
        locally_closed: AtomicBool::new(false),
        generation: AtomicU32::new(1),
        video_generation: AtomicU32::new(1),
        muted: AtomicBool::new(false),
        camera_enabled: AtomicBool::new(false),
        initial_camera_off_pending: AtomicBool::new(false),
        initial_camera_off_deadlines: Mutex::new(None),
        duration_deadline: Mutex::new(None),
        rx_video_packets_seen: Arc::new(AtomicBool::new(false)),
        peer_camera_on: AtomicBool::new(true),
        video_watch: Mutex::default(),
        rx_video_keyframe_seen: Arc::new(AtomicBool::new(false)),
        joined_commands_ready: AtomicBool::new(false),
        submission: SendAdmission::default(),
        metrics: MediaMetrics::default(),
        mutations_submitted: AtomicBool::new(false),
        incoming: Some(mailbox.clone()),
        conference: None,
        conference_start: None,
        conference_commands: Mutex::new(std::collections::VecDeque::new()),
        direct_commands: Mutex::new(std::collections::VecDeque::new()),
        audio,
        video,
        video_keyframe_requests,
        done: Mutex::new(None),
        notify: Notify::new(),
    });
    {
        let mut active = inner
            .active
            .lock()
            .map_err(|_| service_error(CallErrorCode::Closed))?;
        if active.as_ref().is_some_and(|old| !old.reusable()) {
            return Ok(IncomingPreparation::Ignored);
        }
        // Installation precedes profile proof and the first Auth wait. A Cancel
        // queued immediately after reservation therefore has an actor mailbox.
        *active = Some(worker.clone());
    }
    if !request.registration.mark_registered() {
        worker.finish(BackendOutcome::Ended);
        return Ok(IncomingPreparation::Ignored);
    }
    let (send, receive) = oneshot::channel();
    let prepared = Arc::new(Mutex::new(Some(send)));
    let runtime = tokio::runtime::Handle::current();
    let actor_inner = inner.clone();
    let actor_worker = worker.clone();
    if thread::Builder::new()
        .name("wechat-incoming-call".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Actor::new(
                    actor_inner.clone(),
                    actor_worker.clone(),
                    request,
                    mailbox,
                    commands,
                    receive_audio,
                    receive_video,
                    keyframe_rx,
                    prepared.clone(),
                    runtime,
                )?
                .run()
            }))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Incoming call worker panicked")));
            actor_worker.media_stop.store(true, Ordering::Release);
            let no_mutation = !actor_worker.mutations_submitted.load(Ordering::Acquire);
            let core = actor_inner.core.upgrade();
            let mut confirmed = result.is_ok();
            if let Some(core) = &core {
                let retained = if no_mutation {
                    core.store.close_call_locally(
                        &actor_worker.lease.authority().account_id,
                        actor_worker.identity.call_id(),
                        wechat_store::CallLocalEndReason::NoRemoteMutation,
                    )
                } else {
                    core.store.finish_call(
                        &actor_worker.lease.authority().account_id,
                        actor_worker.identity.call_id(),
                        confirmed,
                    )
                };
                if retained.is_err() {
                    confirmed = false;
                }
            }
            let terminal = confirmed || no_mutation;
            actor_worker.finish(if terminal {
                BackendOutcome::Ended
            } else {
                BackendOutcome::Uncertain
            });
            let service = core.and_then(|core| {
                core.call_service(&actor_worker.lease.authority().account_id)
                    .ok()
            });
            if let Some(service) = service {
                if confirmed {
                    let _ = service.verified_incoming_terminal(
                        actor_worker.lease.authority(),
                        &actor_worker.identity,
                    );
                } else if !terminal {
                    let _ = service
                        .incoming_uncertain(actor_worker.lease.authority(), &actor_worker.identity);
                }
            }
            let initial = if confirmed {
                IncomingPreparation::Ended
            } else if terminal {
                IncomingPreparation::Ignored
            } else {
                IncomingPreparation::Uncertain
            };
            reply_prepared(&prepared, initial);
        })
        .is_err()
    {
        worker.finish(BackendOutcome::Ended);
        return Ok(IncomingPreparation::Ignored);
    }
    receive.await.unwrap_or(Ok(IncomingPreparation::Uncertain))
}

pub(super) fn reply_prepared(prepared: &PreparationReply, outcome: IncomingPreparation) -> bool {
    prepared
        .lock()
        .ok()
        .and_then(|mut send| send.take())
        .is_some_and(|send| send.send(Ok(outcome)).is_ok())
}

struct Actor {
    inner: Arc<Inner>,
    worker: Arc<Worker>,
    core: Arc<Core>,
    request: IncomingRequest,
    mailbox: Arc<Mailbox>,
    commands: Receiver<Command>,
    audio: Option<Receiver<QueuedAudio>>,
    video: Option<Receiver<QueuedVideo>>,
    keyframe_rx: Option<Receiver<u32>>,
    prepared: PreparationReply,
    transport: FencedTransport,
    state: AccountState,
    authority: AppAuthority,
    tasks: Tasks,
    session: Option<NativeIncomingSession>,
    sink: Option<BackendSink>,
    preconnect: Option<PreconnectHandle>,
    media: Option<thread::JoinHandle<Result<()>>>,
    joined_deadline: Option<Instant>,
    last_av_ts: u64,
    ignored_cancellations: u64,
}
impl Actor {
    #[allow(clippy::too_many_arguments)]
    fn new(
        inner: Arc<Inner>,
        worker: Arc<Worker>,
        request: IncomingRequest,
        mailbox: Arc<Mailbox>,
        commands: Receiver<Command>,
        audio: Receiver<QueuedAudio>,
        video: Receiver<QueuedVideo>,
        keyframe_rx: Receiver<u32>,
        prepared: PreparationReply,
        runtime: tokio::runtime::Handle,
    ) -> Result<Self> {
        let core = inner.core.upgrade().context("Call core closed")?;
        let admitted = core.call_authority(&worker.lease.authority().account_id)?;
        ensure!(
            admitted.current()
                && admitted.authority() == worker.lease.authority()
                && request.guard.is_current(),
            "Incoming account admission revoked"
        );
        begin_operational_call(&worker, &core, &runtime)?;
        let state = core.account_state(&worker.lease.authority().account_id)?;
        ensure!(
            state.own_username == request.notification.own_username,
            "Incoming account identity changed"
        );
        let authority = AppAuthority {
            account_generation: nonzero64(worker.lease.authority().generation.as_bytes()),
            logout_epoch: 0,
            credential_digest: authorization(&state)?,
        };
        let transport = FencedTransport {
            core: inner.core.clone(),
            account: worker.lease.authority().account_id.clone(),
            lease: worker.lease.clone(),
            call_id: worker.identity.call_id().into(),
            ordinal: AtomicU64::new(1),
            worker: worker.clone(),
            admission: ControlAdmission::Incoming(request.guard.clone()),
            runtime,
            timeout: CALL_RPC_TIMEOUT,
            #[cfg(test)]
            test_io: inner.test_io.clone(),
        };
        Ok(Self {
            inner,
            worker,
            core,
            request,
            mailbox,
            commands,
            audio: Some(audio),
            video: Some(video),
            keyframe_rx: Some(keyframe_rx),
            prepared,
            transport,
            state,
            authority,
            tasks: Tasks::new()?,
            session: None,
            sink: None,
            preconnect: None,
            media: None,
            joined_deadline: None,
            last_av_ts: 0,
            ignored_cancellations: 0,
        })
    }
    #[expect(clippy::too_many_lines)]
    fn run(mut self) -> Result<()> {
        if self.drain_commands()? {
            return Ok(());
        }
        let Some(NotificationPayload::Invite(invite)) = self
            .request
            .notification
            .control
            .ilink()
            .map(|c| &c.payload)
        else {
            bail!("Incoming invitation unavailable")
        };
        let is_video = self.worker.call_type == CallType::Video;
        let (offer, mut parameters) = if is_video {
            (
                VoiceOffer::from_owned_random_video_hd(
                    self.state.device.client_version,
                    crypto::random::<32>()?,
                    VideoOfferOptions::default(),
                )?,
                independent_video_parameters(false)?,
            )
        } else {
            (
                VoiceOffer::from_owned_random(
                    self.state.device.client_version,
                    crypto::random::<32>()?,
                )?,
                independent_voice_parameters()?,
            )
        };
        parameters.apply_offer(&offer);
        let account = &self.worker.lease.authority().account_id;
        let cached = self.inner.cached_app_session(account, self.authority);
        let cached_app = cached.is_some();
        let timing = call_timing_enabled();
        let auth_started = (timing && !cached_app).then(Instant::now);
        let session = match cached {
            Some(app) => NativeIncomingSession::from_authenticated(
                &self.state,
                self.authority,
                app,
                parameters,
                invite,
                &self.request.notification.caller_username,
            ),
            None => NativeIncomingSession::authenticate(
                &self.transport,
                &mut self.state,
                self.authority,
                self.tasks.host,
                crypto::random::<32>()?,
                parameters,
                invite,
                &self.request.notification.caller_username,
            ),
        };
        let auth_ms = auth_started.map_or(0, |start| start.elapsed().as_millis());
        match session {
            Ok(session) => {
                if !cached_app {
                    self.inner
                        .store_app_session(&self.worker.lease, session.app_session().clone());
                }
                self.session = Some(session);
            }
            Err(error) => {
                if timing {
                    eprintln!("[wechat-call-timing] incoming cached_app={cached_app} auth={auth_ms}ms ack=0ms");
                }
                if self.drain_commands()? {
                    return Ok(());
                }
                return Err(error);
            }
        }
        if self.drain_commands()? {
            return Ok(());
        }
        let ack_started = timing.then(Instant::now);
        let ack = self
            .session
            .as_mut()
            .expect("incoming session")
            .ringing_ack(
                &self.transport,
                &mut self.state,
                self.authority,
                self.tasks.next()?,
            );
        if let Some(start) = ack_started {
            let ack_ms = start.elapsed().as_millis();
            eprintln!("[wechat-call-timing] incoming cached_app={cached_app} auth={auth_ms}ms ack={ack_ms}ms");
        }
        if let Err(error) = ack {
            if error.is::<CallRpcNotSubmitted>() && self.drain_commands()? {
                return Ok(());
            }
            return Err(error);
        }
        if self.phase() == IncomingPhase::Finished {
            return Ok(());
        }
        self.register_member()?;
        if self.drain_commands()? {
            return Ok(());
        }
        ensure!(
            reply_prepared(&self.prepared, IncomingPreparation::Acked),
            "Incoming preparation receiver closed"
        );
        self.start_preconnect();
        if self.wait_first_answer_window()? {
            return Ok(());
        }
        let mut first_poll = true;
        loop {
            if self.drain_commands()? {
                return Ok(());
            }
            if self.awaiting_reject() {
                // Broker admission precedes asynchronous backend delivery.
                // Keep the actor, but do not retry its already fenced poll.
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            ensure!(
                self.worker.authorized(),
                "Incoming account authority revoked"
            );
            if self.phase() == IncomingPhase::Joined {
                if self.local_stop_requested()
                    || !self.worker.authorized()
                    || self.worker.media_stop.load(Ordering::Acquire)
                {
                    return self.exit(false);
                }
                if self
                    .joined_deadline
                    .is_some_and(|deadline| Instant::now() >= deadline)
                {
                    return self.exit(true);
                }
                if let Err(error) = self.start_media() {
                    if error.is::<UnsupportedCallMedia>() {
                        return self.exit(false);
                    }
                    return Err(error);
                }
                if self.media.is_some() {
                    self.worker
                        .joined_commands_ready
                        .store(true, Ordering::Release);
                    let transport = &self.transport;
                    let state = &mut self.state;
                    let authority = self.authority;
                    let tasks = &mut self.tasks;
                    let session = self.session.as_mut().expect("incoming session");
                    let worker = &self.worker;
                    let is_video = self.worker.call_type == CallType::Video;
                    let last_av_ts = &mut self.last_av_ts;
                    drain_direct_switch_av(worker, &mut |cam| {
                        let mic = !worker.muted.load(Ordering::Acquire);
                        let cam = is_video && cam;
                        let now = u64::try_from(
                            SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros(),
                        )?;
                        *last_av_ts = last_av_ts.saturating_add(1).max(now);
                        self.inner.invalidate_app_session_on_error(
                            &worker.lease.authority().account_id,
                            session.switch_av(
                                transport,
                                state,
                                authority,
                                mic,
                                cam,
                                *last_av_ts,
                                tasks.next()?,
                            ),
                        )
                    })?;
                }
            } else {
                // No controller owns this offer yet; see unanswered.rs.
                match self.unanswered()? {
                    Unanswered::Poll => {}
                    Unanswered::Wait => continue,
                    Unanswered::Ended => return Ok(()),
                }
            }
            let poll = if first_poll && self.phase() == IncomingPhase::Acknowledged {
                let timeout =
                    std::mem::replace(&mut self.transport.timeout, Duration::from_secs(60));
                let result = self.poll();
                self.transport.timeout = timeout;
                result
            } else {
                self.poll()
            };
            match poll {
                Ok(PollOutcome::Terminal) => return self.finish_remote(),
                Ok(PollOutcome::Submitted) => {
                    first_poll = false;
                }
                Ok(PollOutcome::Unsent) => continue,
                Err(error) if error.is::<CallLiveSyncInterrupted>() => {
                    first_poll = false;
                    continue;
                }
                Err(error) if error.is::<CallRpcNotSubmitted>() => {
                    if self.drain_commands()? {
                        return Ok(());
                    }
                    if self.phase() == IncomingPhase::Joined
                        && (self.local_stop_requested() || !self.worker.authorized())
                    {
                        return self.exit(false);
                    }
                    return Err(error);
                }
                Err(error)
                    if error.is::<UnsupportedCallMedia>()
                        && self.phase() == IncomingPhase::Joined =>
                {
                    return self.exit(false)
                }
                Err(error) => return Err(error),
            }
            // A malformed peer must not turn a zero-timeout server into a busy
            // loop; this also bounds local command latency between polls.
            if !self.worker.duration_limit_due() {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    fn phase(&self) -> IncomingPhase {
        self.session
            .as_ref()
            .map_or(IncomingPhase::Invited, NativeIncomingSession::phase)
    }
    fn local_stop_requested(&self) -> bool {
        self.worker.stop.load(Ordering::Acquire)
            || self
                .sink
                .as_ref()
                .is_some_and(BackendSink::has_accepted_end)
    }
    fn register_member(&self) -> Result<()> {
        let room = self
            .session
            .as_ref()
            .context("Missing incoming session")?
            .room();
        // Publish the already authenticated member before exposing it through
        // the broker. Delivery cannot keep an old snapshot past this point.
        self.mailbox.publish_member(room.own_member)?;
        self.core
            .call_service(&self.worker.lease.authority().account_id)?
            .set_incoming_member(
                self.worker.lease.authority(),
                &self.worker.identity,
                room.room,
                room.room_key,
                room.own_member,
            )?;
        Ok(())
    }
    fn poll(&mut self) -> Result<PollOutcome> {
        let was_acknowledged = self.phase() == IncomingPhase::Acknowledged;
        let ignored = self.ignored_cancellations;
        let result = self
            .session
            .as_mut()
            .context("Missing incoming session")?
            .poll(
                &self.transport,
                &mut self.state,
                self.authority,
                self.tasks.next()?,
            );
        if result
            .as_ref()
            .is_err_and(|error| error.is::<CallRpcNotSubmitted>())
        {
            if self.drain_commands()? {
                return Ok(PollOutcome::Terminal);
            }
            if was_acknowledged && self.phase() == IncomingPhase::Joined {
                return Ok(PollOutcome::Unsent);
            }
            if self.awaiting_reject() {
                return Ok(PollOutcome::Unsent);
            }
            if self.ignored_cancellations != ignored
                && self.worker.authorized()
                && self.transport.admits(false, false)
            {
                // A queued Cancel briefly fenced this unsent poll, then the
                // source phase proved it inapplicable (for example after Join).
                // Its task remains spent; the next normal poll gets a new task.
                return Ok(PollOutcome::Unsent);
            }
            if let Some(terminal) = self.unanswered_after_unsent_poll()? {
                return Ok(if terminal {
                    PollOutcome::Terminal
                } else {
                    PollOutcome::Unsent
                });
            }
        }
        let progress = result?;
        if let (Some(sink), Some(code)) = (
            self.sink.as_ref(),
            self.session
                .as_ref()
                .and_then(|session| session.peer_member_status()),
        ) {
            let _ = self.transport.runtime.block_on(sink.peer_status(code));
        }
        if matches!(progress, SyncProgress::MediaReady) {
            if let (Some(sink), Some(muted)) = (
                self.sink.as_ref(),
                self.session
                    .as_ref()
                    .and_then(|session| session.peer_microphone_muted()),
            ) {
                let _ = self.transport.runtime.block_on(sink.peer_microphone(muted));
            }
            if let (Some(sink), Some(camera)) = (
                self.sink.as_ref(),
                self.session
                    .as_ref()
                    .and_then(|session| session.peer_camera_enabled()),
            ) {
                self.worker.peer_camera_on.store(camera, Ordering::Release);
                let _ = self.transport.runtime.block_on(sink.peer_camera(camera));
            }
        }
        Ok(if matches!(progress, SyncProgress::Terminal(_)) {
            PollOutcome::Terminal
        } else {
            PollOutcome::Submitted
        })
    }
    fn drain_commands(&mut self) -> Result<bool> {
        self.wait_for_commands(Duration::ZERO)
    }
    fn wait_for_commands(&mut self, wait: Duration) -> Result<bool> {
        for index in 0..8 {
            let command =
                match self
                    .commands
                    .recv_timeout(if index == 0 { wait } else { Duration::ZERO })
                {
                    Ok(command) => self.mailbox.next(command),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => bail!("Incoming actor mailbox closed"),
                };
            match command {
                Command::Cancel { note, result, .. } => {
                    let verdict = self.cancel_note(&note);
                    let ended = matches!(verdict, Ok(IncomingCancellation::Ended));
                    if matches!(verdict, Ok(IncomingCancellation::Ignored)) {
                        self.ignored_cancellations = self
                            .ignored_cancellations
                            .checked_add(1)
                            .context("Incoming cancellation counter exhausted")?;
                    }
                    let uncertain =
                        verdict.is_err() || matches!(verdict, Ok(IncomingCancellation::Uncertain));
                    let _ = result
                        .send(verdict.map_err(|_| service_error(CallErrorCode::OutcomeUnknown)));
                    if uncertain {
                        bail!("Incoming cancellation state uncertain");
                    }
                    if ended {
                        return Ok(true);
                    }
                }
                Command::Action {
                    request,
                    sink,
                    result,
                } => {
                    let operation = request.ticket.operation();
                    let verdict = self.perform_action(&request, sink);
                    let failed = verdict.is_err();
                    let ended = matches!(verdict, Ok(BackendOutcome::Ended));
                    let _ = result
                        .send(verdict.map_err(|_| service_error(CallErrorCode::OutcomeUnknown)));
                    if failed {
                        bail!("Incoming owner action unresolved");
                    }
                    if ended {
                        return Ok(true);
                    }
                    ensure!(
                        operation == Operation::Answer,
                        "Unexpected incoming owner action"
                    );
                }
            }
        }
        Ok(self.phase() == IncomingPhase::Finished)
    }
    fn cancel_note(&mut self, note: &IncomingNotification) -> Result<IncomingCancellation> {
        ensure!(
            note.lease.current()
                && self.worker.authorized()
                && note.lease.authority() == self.worker.lease.authority()
                && note.own_username == self.request.notification.own_username
                && note.header_from == self.request.notification.header_from
                && note
                    .core
                    .upgrade()
                    .is_some_and(|core| Arc::ptr_eq(&core, &self.core)),
            "Incoming cancellation authority mismatch"
        );
        let note_ctrl = note
            .control
            .ilink()
            .context("Incoming cancellation payload mismatch")?;
        ensure!(
            note_ctrl.conference.unknown_fields.is_empty()
                && note_ctrl
                    .carrier
                    .fields()
                    .iter()
                    .all(|field| (1..=2).contains(&field.number)),
            "Unknown incoming cancellation carrier fields"
        );
        let NotificationPayload::Cancel(cancel) = &note_ctrl.payload else {
            bail!("Incoming cancellation payload mismatch")
        };
        let ended = if let Some(session) = self.session.as_mut() {
            session.retire_cancel(&self.state, self.authority, cancel)?
        } else {
            let Some(NotificationPayload::Invite(invite)) = self
                .request
                .notification
                .control
                .ilink()
                .map(|c| &c.payload)
            else {
                bail!("Missing original invitation")
            };
            ensure!(
                cancel.unknown_fields.is_empty(),
                "Unknown cancellation fields"
            );
            cancel.room_id == invite.room_id
                && cancel.room_key == invite.room_key
                && cancel.member_id == invite.member_id
        };
        if ended {
            self.abort_preconnect();
            self.worker.media_stop.store(true, Ordering::Release);
            Ok(IncomingCancellation::Ended)
        } else {
            Ok(IncomingCancellation::Ignored)
        }
    }
    fn perform_action(
        &mut self,
        request: &BackendRequest,
        sink: BackendSink,
    ) -> Result<BackendOutcome> {
        ensure!(
            request.ticket.identity() == self.worker.identity
                && request.ticket.authority() == self.worker.lease.authority()
                && request.peer_id == self.request.notification.caller_username
                && request.call_type == self.worker.call_type
                && self.worker.authorized(),
            "Incoming winner identity mismatch"
        );
        ensure!(
            self.phase() == IncomingPhase::Acknowledged,
            "Incoming owner operation in wrong source phase"
        );
        match request.ticket.operation() {
            Operation::Answer => {
                ensure!(
                    sink.is_current()
                        && self.worker.authorized()
                        && !self.worker.stop.load(Ordering::Acquire),
                    "Incoming Answer admission revoked"
                );
                self.worker.muted.store(request.muted, Ordering::Release);
                self.worker
                    .camera_enabled
                    .store(request.camera_enabled, Ordering::Release);
                let join_camera = if self.worker.call_type == CallType::Video {
                    if !request.camera_enabled {
                        // Direct video rooms must join with the video status bit set so the
                        // relay forwards initial keyframe requests and the caller enters
                        // normal video recovery; SwitchAV clears the camera bit once media
                        // starts flowing or after the startup grace window.
                        self.worker.schedule_initial_camera_off();
                    }
                    true
                } else {
                    request.camera_enabled
                };
                self.transport.admission = ControlAdmission::Owner(sink.clone());
                self.sink = Some(sink);
                // Answer retires the pre-answer offer guard while Join is in flight;
                // keep the pre-connected relay socket alive and draining seq=0 packets
                // until start_media claims it or Join fails.
                if let Some(pre) = self.preconnect.as_ref() {
                    pre.mark_answering();
                }
                let result = self.inner.invalidate_app_session_on_error(
                    &self.worker.lease.authority().account_id,
                    self.session
                        .as_mut()
                        .expect("incoming session")
                        .accept_with_camera(
                            &self.transport,
                            &mut self.state,
                            self.authority,
                            join_camera,
                            self.tasks.next()?,
                        ),
                );
                if let Err(error) = result {
                    self.abort_preconnect();
                    if error.is::<UnsupportedCallMedia>() && self.phase() == IncomingPhase::Joined {
                        self.exit(false)?;
                        return Ok(BackendOutcome::Ended);
                    }
                    if error.is::<CallRpcNotSubmitted>() && self.drain_commands()? {
                        return Ok(BackendOutcome::Ended);
                    }
                    return Err(error);
                }
                if let Err(error) = self.register_member() {
                    self.abort_preconnect();
                    let stale_binding = error
                        .downcast_ref::<CallServiceError>()
                        .is_some_and(|error| error.0 == CallErrorCode::Stale);
                    if stale_binding
                        && self.phase() == IncomingPhase::Joined
                        && self.worker.authorized()
                        && self
                            .sink
                            .as_ref()
                            .is_some_and(BackendSink::lost_incoming_answer_owner)
                    {
                        // Join is already accepted, but its original controller
                        // disappeared before any media was admitted. Clean up
                        // once instead of reviving it through the normal owner
                        // grace period. Established calls keep their own grace.
                        self.worker.media_stop.store(true, Ordering::Release);
                        self.exit(false)?;
                        return Ok(BackendOutcome::Ended);
                    }
                    return Err(error);
                }
                let deadline = Instant::now() + self.inner.config.max_duration;
                self.joined_deadline = Some(deadline);
                self.worker.arm_duration_deadline(deadline);
                Ok(BackendOutcome::Admitted)
            }
            Operation::Reject => {
                self.abort_preconnect();
                ensure!(
                    sink.is_terminal_current(),
                    "Incoming Reject admission revoked"
                );
                self.transport.admission = ControlAdmission::Terminal(sink);
                let result = self.inner.invalidate_app_session_on_error(
                    &self.worker.lease.authority().account_id,
                    self.session.as_mut().expect("incoming session").reject(
                        &self.transport,
                        &mut self.state,
                        self.authority,
                        self.tasks.next()?,
                    ),
                );
                if let Err(error) = result {
                    if error.is::<CallRpcNotSubmitted>() && self.drain_commands()? {
                        return Ok(BackendOutcome::Ended);
                    }
                    return Err(error);
                }
                Ok(BackendOutcome::Ended)
            }
            _ => bail!("Unsupported incoming owner operation"),
        }
    }
    fn start_preconnect(&mut self) {
        if self.preconnect.is_some() || self.phase() != IncomingPhase::Acknowledged {
            return;
        }
        let video_trace = std::env::var("WX_CALL_VIDEO_TRACE").as_deref() == Ok("1");
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let candidates = match session.ringing_relay_candidates() {
            Ok(candidates) => candidates,
            Err(error) => {
                if video_trace {
                    eprintln!(
                        "[wechat-call-video] incoming relay preconnect candidates err: {error:#}"
                    );
                }
                return;
            }
        };
        if candidates.is_empty() {
            if video_trace {
                eprintln!(
                    "[wechat-call-video] incoming relay preconnect skipped: 0 ack candidates"
                );
            }
            return;
        }
        let (connection_index, udp_index) = super::media::select_relay_indices(&candidates);
        let target = match session.ringing_relay_target(
            &self.state,
            self.authority,
            connection_index,
            udp_index,
        ) {
            Ok(Some(target)) => target,
            Ok(None) => {
                if video_trace {
                    eprintln!(
                        "[wechat-call-video] incoming relay preconnect skipped: target unavailable (candidates={})",
                        candidates.len()
                    );
                }
                return;
            }
            Err(error) => {
                if video_trace {
                    eprintln!(
                        "[wechat-call-video] incoming relay preconnect target err: {error:#}"
                    );
                }
                return;
            }
        };
        let core = Arc::downgrade(&self.core);
        let worker = self.worker.clone();
        let mailbox = self.mailbox.clone();
        self.preconnect =
            PreconnectHandle::start(&self.worker, target, "incoming", move |answering| {
                answering || unanswered::preconnect_admitted(&core, &worker, &mailbox)
            });
    }

    fn take_matching_preconnected_relay(
        &mut self,
        candidates: &[(usize, usize, std::net::SocketAddr)],
        own_member: u16,
    ) -> Option<PreconnectedRelay> {
        let pre = self.preconnect.take()?;
        let endpoint_matches = candidates
            .iter()
            .any(|&(_, _, ep)| ep == pre.target.endpoint);
        if pre.target.own_member != own_member || !endpoint_matches {
            return None;
        }
        pre.claim(INCOMING_PRECONNECT_HANDOFF_WAIT)
    }

    fn abort_preconnect(&mut self) {
        drop(self.preconnect.take());
    }

    fn start_media(&mut self) -> Result<()> {
        if self.media.is_some() {
            return Ok(());
        }
        let session = self.session.as_mut().context("Missing incoming session")?;
        if !session.media_ready(&self.state, self.authority)? {
            return Ok(());
        }
        let sink = self.sink.clone().context("Incoming owner missing")?;
        ensure!(
            sink.is_current() && self.worker.current(),
            "Incoming media admission revoked"
        );
        let (candidates, own_member) = {
            let session = self.session.as_ref().context("Missing incoming session")?;
            (
                session.relay_candidates()?,
                session.room().own_member as u16,
            )
        };
        let preconnected = self.take_matching_preconnected_relay(&candidates, own_member);
        let (connection_index, udp_index) = preconnected
            .as_ref()
            .and_then(|ready| {
                candidates
                    .iter()
                    .find(|&&(_, _, ep)| ep == ready.endpoint())
                    .map(|&(c, u, _)| (c, u))
            })
            .unwrap_or_else(|| super::media::select_relay_indices(&candidates));
        if std::env::var("WX_CALL_VIDEO_TRACE").as_deref() == Ok("1") {
            let listed: Vec<String> = candidates
                .iter()
                .map(|(c, u, ep)| format!("{c}/{u}={ep}"))
                .collect();
            eprintln!(
                "[wechat-call-video] join relay candidates={} selected={connection_index}/{udp_index} preconnected={} list=[{}]",
                candidates.len(),
                preconnected.is_some(),
                listed.join(",")
            );
        }
        let session = self.session.as_mut().context("Missing incoming session")?;
        let media = session.take_media(&self.state, self.authority, connection_index, udp_index)?;
        if let Some(code) = session.peer_member_status() {
            let _ = self.transport.runtime.block_on(sink.peer_status(code));
        }
        if let Some(muted) = session.peer_microphone_muted() {
            let _ = self.transport.runtime.block_on(sink.peer_microphone(muted));
        }
        if let Some(camera) = session.peer_camera_enabled() {
            self.worker.peer_camera_on.store(camera, Ordering::Release);
            let _ = self.transport.runtime.block_on(sink.peer_camera(camera));
        }
        let audio = self
            .audio
            .take()
            .context("Incoming audio already consumed")?;
        let video = self.video.take();
        let keyframe_rx = self
            .keyframe_rx
            .take()
            .context("Incoming keyframe receiver already consumed")?;
        let is_video = self.worker.call_type == CallType::Video;
        if is_video {
            self.worker.arm_initial_camera_off(
                self.inner.config.direct_camera_off_grace,
                self.inner.config.direct_camera_off_recovery_grace,
            );
        }
        if self.worker.muted.load(Ordering::Acquire) {
            if let Ok(mut queue) = self.worker.direct_commands.lock() {
                let (reply, _) = oneshot::channel();
                queue.push_back(DirectCommand {
                    sets_camera: false,
                    reply,
                });
            }
        }
        let config = self.inner.config.clone();
        let worker = self.worker.clone();
        let runtime = self.transport.runtime.clone();
        self.media = Some(
            thread::Builder::new()
                .name("wechat-call-media".into())
                .spawn(move || {
                    let result = super::media::run_with_preconnected_relay(
                        &config,
                        &worker,
                        media,
                        audio,
                        is_video.then_some(video).flatten(),
                        keyframe_rx,
                        preconnected,
                        &sink,
                        &runtime,
                    );
                    worker.media_stop.store(true, Ordering::Release);
                    result
                })?,
        );
        Ok(())
    }
    // Only a started transport that ran to a clean stop can complete a call.
    // A silent call needs no decoded samples and no minimum duration.
    fn stop_media(&mut self) -> bool {
        self.abort_preconnect();
        self.worker.media_stop.store(true, Ordering::Release);
        if let Some(sink) = &self.sink {
            let _ = self.transport.runtime.block_on(sink.ending());
        }
        if let Some(media) = self.media.take() {
            match media.join() {
                Ok(Ok(())) => return true,
                Ok(Err(error)) => {
                    let _ = record_media_failure(
                        &self.core,
                        &self.worker.lease.authority().account_id,
                        self.worker.identity.call_id(),
                        &self.worker,
                        &error,
                    );
                }
                Err(_) => {
                    let _ = self.core.store.put_runtime(
                        &self.worker.lease.authority().account_id,
                        &format!("call-media-error:{}", self.worker.identity.call_id()),
                        b"media_failed",
                    );
                }
            }
        }
        false
    }
    fn finish_remote(&mut self) -> Result<()> {
        let status = self.session.as_ref().and_then(|s| s.peer_member_status());
        let left = self
            .sink
            .as_ref()
            .is_some_and(|sink| admission::peer_left(sink, status));
        let success = self.stop_media() && left && self.worker.authorized();
        let result = match self.phase() {
            IncomingPhase::Finished => Ok(()),
            IncomingPhase::TerminalPending => self
                .session
                .as_mut()
                .expect("incoming session")
                .finish_remote(
                    &self.transport,
                    &mut self.state,
                    self.authority,
                    self.tasks.next()?,
                    success,
                ),
            _ => bail!("Incoming terminal context unavailable"),
        };
        self.inner
            .invalidate_app_session_on_error(&self.worker.lease.authority().account_id, result)
    }
    fn exit(&mut self, duration_limit_reached: bool) -> Result<()> {
        let hangup = self
            .sink
            .as_ref()
            .is_some_and(BackendSink::has_accepted_end);
        let owner_current = self.sink.as_ref().is_some_and(BackendSink::is_current);
        let normal_end = hangup
            || (duration_limit_reached
                && owner_current
                && !self.worker.media_stop.load(Ordering::Acquire));
        let success = self.stop_media() && normal_end && self.worker.authorized();
        let result = self
            .session
            .as_mut()
            .context("Missing incoming session")?
            .exit(
                &self.transport,
                &mut self.state,
                self.authority,
                self.tasks.next()?,
                success,
            );
        self.inner
            .invalidate_app_session_on_error(&self.worker.lease.authority().account_id, result)
    }
}
impl Drop for Actor {
    fn drop(&mut self) {
        self.stop_media();
    }
}

pub(super) enum Command {
    Action {
        request: Box<BackendRequest>,
        sink: BackendSink,
        result: oneshot::Sender<std::result::Result<BackendOutcome, CallServiceError>>,
    },
    Cancel {
        note: Arc<IncomingNotification>,
        fenced: bool,
        result: oneshot::Sender<std::result::Result<IncomingCancellation, CallServiceError>>,
    },
}

enum PollOutcome {
    Submitted,
    Unsent,
    Terminal,
}
pub(super) struct Mailbox {
    send: SyncSender<Command>,
    answer_queued: Notify,
    pending_cancellations: AtomicU32,
    room: u64,
    room_key: u64,
    member: AtomicU32,
    delivery: Mutex<()>,
    pub(in crate::calls::native) unready_grace: unanswered::UnreadyGrace,
}
impl Mailbox {
    pub(super) fn new(room: u64, room_key: u64, member: u32) -> (Arc<Self>, Receiver<Command>) {
        let (send, receive) = mpsc::sync_channel(8);
        (
            Arc::new(Self {
                send,
                answer_queued: Notify::new(),
                pending_cancellations: AtomicU32::new(0),
                room,
                room_key,
                member: AtomicU32::new(member),
                delivery: Mutex::new(()),
                unready_grace: unanswered::UnreadyGrace::default(),
            }),
            receive,
        )
    }
    pub(super) fn cancellation_pending(&self) -> bool {
        self.pending_cancellations.load(Ordering::Acquire) != 0
    }
    pub(super) fn publish_member(&self, member: u32) -> Result<()> {
        let _delivery = self
            .delivery
            .lock()
            .map_err(|_| anyhow::anyhow!("Incoming mailbox closed"))?;
        self.member.store(member, Ordering::Release);
        Ok(())
    }
    pub(super) fn next(&self, command: Command) -> Command {
        if matches!(&command, Command::Cancel { fenced: true, .. }) {
            self.pending_cancellations.fetch_sub(1, Ordering::AcqRel);
        }
        command
    }
    fn fences_submission(&self, note: &IncomingNotification) -> bool {
        if let Some((room_id, room_key)) = note.control.legacy_cancel() {
            return u64::from(room_id) == self.room
                && room_key.is_none_or(|key| key == self.room_key);
        }
        let Some(ctrl) = note.control.ilink() else {
            return true;
        };
        let NotificationPayload::Cancel(cancel) = &ctrl.payload else {
            return true;
        };
        if !cancel.unknown_fields.is_empty()
            || !ctrl.conference.unknown_fields.is_empty()
            || ctrl
                .carrier
                .fields()
                .iter()
                .any(|field| !(1..=2).contains(&field.number))
        {
            return true;
        }
        // A future/foreign member is delivered for classification after an
        // already returned ACK/Join, but cannot interrupt a still-unsent action.
        cancel.room_id == Some(self.room)
            && cancel.room_key == Some(self.room_key)
            && cancel.member_id == Some(self.member.load(Ordering::Acquire))
    }
}

pub(super) async fn action(
    inner: Arc<Inner>,
    request: BackendRequest,
    sink: BackendSink,
) -> std::result::Result<BackendOutcome, CallServiceError> {
    let worker = active(&inner, &request.ticket.identity())?;
    if worker.lease.authority() != request.ticket.authority() || worker.peer_id != request.peer_id {
        return Err(service_error(CallErrorCode::Stale));
    }
    let mailbox = worker
        .incoming
        .as_ref()
        .ok_or_else(|| service_error(CallErrorCode::Unsupported))?;
    let (send, receive) = oneshot::channel();
    let answering = request.ticket.operation() == Operation::Answer;
    mailbox
        .send
        .try_send(Command::Action {
            request: Box::new(request),
            sink,
            result: send,
        })
        .map_err(|_| service_error(CallErrorCode::Capacity))?;
    if answering {
        mailbox.answer_queued.notify_one();
    }
    receive
        .await
        .unwrap_or(Err(service_error(CallErrorCode::OutcomeUnknown)))
}
pub(super) async fn cancel(
    inner: Arc<Inner>,
    identity: CallIdentity,
    note: Arc<IncomingNotification>,
) -> std::result::Result<IncomingCancellation, CallServiceError> {
    let worker = active(&inner, &identity)?;
    if worker.lease.authority() != note.lease.authority()
        || !worker.authorized()
        || !note.lease.current()
    {
        return Ok(IncomingCancellation::Uncertain);
    }
    let Some(mailbox) = worker.incoming.as_ref() else {
        return Ok(IncomingCancellation::Ignored);
    };
    let (send, receive) = oneshot::channel();
    {
        // Complete a member snapshot and nonblocking delivery together. A
        // snapshot taken before ACK/Join publication must reach its drain;
        // it cannot enqueue afterward with a stale non-fencing decision.
        let _delivery = mailbox
            .delivery
            .lock()
            .map_err(|_| service_error(CallErrorCode::Closed))?;
        let fenced = mailbox.fences_submission(&note);
        if fenced {
            mailbox.pending_cancellations.fetch_add(1, Ordering::AcqRel);
        }
        if mailbox
            .send
            .try_send(Command::Cancel {
                note,
                fenced,
                result: send,
            })
            .is_err()
        {
            if fenced {
                mailbox.pending_cancellations.fetch_sub(1, Ordering::AcqRel);
            }
            return Err(service_error(CallErrorCode::Capacity));
        }
    }
    match receive.await {
        Ok(outcome) => outcome,
        // A successful terminal action may finish before draining this note.
        // Mailbox closure alone proves nothing; wait for this exact worker's
        // final result before treating a leftover control as a no-op.
        Err(_) => Ok(match worker.wait().await {
            Ok(BackendOutcome::Ended) => IncomingCancellation::Ignored,
            _ => IncomingCancellation::Uncertain,
        }),
    }
}

mod unanswered;
use unanswered::Unanswered;

#[cfg(test)]
mod tests;
