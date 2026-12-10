//! The steps of one account's call actor (`run_account_actor` in `calls.rs`):
//! the state it keeps, one method per `select!` branch and request, and teardown.
//! Attach, early-camera and prewarm steps are in `calls_actor_attach.rs`, media
//! steps in `calls_actor_media.rs`.
use super::*;
use std::ops::ControlFlow;

#[path = "calls_actor_attach.rs"]
mod attach;
#[path = "calls_actor_media.rs"]
mod media;

/// Whether the actor loop goes on, or stops with the disconnect code to report.
pub(super) type Step = ControlFlow<Option<String>>;

/// What the account actor keeps between loop iterations. Fields drop in
/// declaration order, so they are listed in the reverse of their creation order
/// to drop as the locals and arguments they replaced did.
pub(super) struct AccountActor {
    pub(super) pending_alert_deadline: Option<(String, tokio::time::Instant)>,
    pub(super) last_audio_directive: crate::call_notifications::AccountCallAudioDirective,
    pub(super) call_alerts: crate::call_notifications::CallAlertStore,
    pub(super) video_visibility: VisibilityTracker,
    pub(super) camera: CameraTasks,
    pub(super) early_camera: Option<EarlyCamera>,
    pub(super) prewarm: Option<PrewarmAudio>,
    pub(super) audio_tasks: AudioTasks,
    pub(super) attaching: Option<PendingAttachTask>,
    pub(super) active_media: Option<ActiveMediaState>,
    pub(super) owner_tokens: HashMap<String, String>,
    pub(super) pending: HashMap<String, PendingCommand>,
    pub(super) video_channel: Option<Channel<InvokeResponseBody>>,
    pub(super) channel: Channel<DesktopCallPacket>,
    pub(super) control: ControlClient,
    pub(super) ffmpeg: Option<PathBuf>,
    pub(super) endpoint: CallEndpoint,
}

/// Which `select!` branches have something to wait for in one pass.
pub(super) struct ActorWakeups {
    pub(super) has_media: bool,
    pub(super) has_keyframe_task: bool,
    pub(super) has_camera_start: bool,
    pub(super) has_attach: bool,
    pub(super) has_audio_switch: bool,
    pub(super) has_prewarm_opening: bool,
    pub(super) has_early_camera_opening: bool,
    pub(super) prewarm_deadline: Option<tokio::time::Instant>,
    pub(super) should_tick_media: bool,
}

impl AccountActor {
    pub(super) fn new(
        endpoint: CallEndpoint,
        ffmpeg: Option<PathBuf>,
        control: ControlClient,
        channel: Channel<DesktopCallPacket>,
        video_channel: Option<Channel<InvokeResponseBody>>,
        initial_video_visible: bool,
        call_alerts: crate::call_notifications::CallAlertStore,
    ) -> (
        Self,
        watch::Receiver<crate::call_notifications::CallAudioPolicy>,
    ) {
        let mut policy_rx = call_alerts.subscribe();
        let last_audio_directive = if let Some(offer) = control.offer.as_ref() {
            call_alerts.prepare_incoming_offer(&endpoint.account, &offer.call_id)
        } else {
            policy_rx
                .borrow_and_update()
                .directive_for(&endpoint.account)
        };
        if last_audio_directive != crate::call_notifications::AccountCallAudioDirective::default() {
            let _ = channel.send(DesktopCallPacket::OsCallAlert {
                call_id: last_audio_directive.call_id.clone(),
                mode: last_audio_directive.mode,
            });
        }
        let pending_alert_deadline =
            match (&last_audio_directive.mode, &last_audio_directive.call_id) {
                (crate::call_notifications::CallAlertMode::Pending, Some(call_id)) => Some((
                    call_id.clone(),
                    tokio::time::Instant::now() + Duration::from_millis(1500),
                )),
                _ => None,
            };
        (
            Self {
                pending_alert_deadline,
                last_audio_directive,
                call_alerts,
                video_visibility: VisibilityTracker::new(initial_video_visible),
                camera: CameraTasks::default(),
                early_camera: None,
                prewarm: None,
                audio_tasks: AudioTasks::default(),
                attaching: None,
                active_media: None,
                owner_tokens: HashMap::new(),
                pending: HashMap::new(),
                video_channel,
                channel,
                control,
                ffmpeg,
                endpoint,
            },
            policy_rx,
        )
    }

    pub(super) fn wakeups(&self) -> ActorWakeups {
        let has_early_camera_ready = matches!(
            self.early_camera.as_ref().map(|e| &e.state),
            Some(EarlyCameraState::Ready(_))
        );
        ActorWakeups {
            has_media: self.active_media.is_some(),
            has_keyframe_task: self.camera.keyframe.is_some(),
            has_camera_start: self.camera.starting.is_some(),
            has_attach: self.attaching.is_some(),
            has_audio_switch: self.audio_tasks.switching.is_some(),
            has_prewarm_opening: matches!(
                self.prewarm.as_ref().map(|w| &w.audio),
                Some(WarmAudio::Opening { .. })
            ),
            has_early_camera_opening: matches!(
                self.early_camera.as_ref().map(|e| &e.state),
                Some(EarlyCameraState::Opening { .. })
            ),
            prewarm_deadline: self
                .prewarm
                .as_ref()
                .and_then(|w| w.deadline)
                .into_iter()
                .chain(self.early_camera.as_ref().and_then(|e| e.deadline))
                .chain(self.pending_alert_deadline.as_ref().map(|(_, d)| *d))
                .min(),
            should_tick_media: self
                .active_media
                .as_ref()
                .is_some_and(|state| !state.local_media_stopped)
                || (self.active_media.is_none() && has_early_camera_ready),
        }
    }

    pub(super) async fn on_request(&mut self, req: ActorRequest) -> Step {
        match req {
            ActorRequest::Command {
                command,
                early_open,
                reply,
            } => return self.send_command(command, early_open, reply).await,
            ActorRequest::AttachMedia(request) => self.start_attach(request),
            ActorRequest::SetLocalMute { muted } => {
                if let Some(state) = self.active_media.as_mut() {
                    state.muted = muted;
                    if muted {
                        state.mic_level.reset();
                    }
                } else if let Some(task) = self.attaching.as_mut() {
                    task.request.initial_muted = muted;
                }
            }
            ActorRequest::SetSpeakerMuted { muted } => {
                if let Some(state) = self.active_media.as_mut() {
                    state.speaker_muted = muted;
                    if muted {
                        state.speaker_level.reset();
                        if let Some(audio) = state.local_audio.as_mut() {
                            if let Ok(token) = audio.playback.clear() {
                                audio.playback_token = token;
                            }
                        }
                    }
                } else if let Some(task) = self.attaching.as_mut() {
                    task.request.speaker_muted = muted;
                }
            }
            ActorRequest::SetLocalCamera { enabled, reply } => {
                self.set_local_camera(enabled, reply);
            }
            ActorRequest::SetEarlyCamera {
                call_id,
                enabled,
                devices,
                reply,
            } => self.set_early_camera(call_id, enabled, devices, reply),
            ActorRequest::SwitchDevices { selection, reply } => {
                self.switch_devices(selection, reply);
            }
            ActorRequest::StopLocalMedia { call_id } => self.stop_local_media(call_id),
            ActorRequest::StopMedia { call_id } => self.stop_media(call_id),
            ActorRequest::VideoFrameAck => {
                if let Some(state) = self.active_media.as_mut() {
                    state.video_in_flight_since = None;
                    state.flush_video_frames(&self.channel, self.video_channel.as_ref());
                } else if let Some(early) = self.early_camera.as_mut() {
                    early.video_in_flight_since = None;
                    early.flush_self_view(
                        self.video_visibility.is_visible(),
                        &self.channel,
                        self.video_channel.as_ref(),
                    );
                }
            }
            ActorRequest::SetVideoVisible { visible, seq } => self.set_video_visible(visible, seq),
        }
        ControlFlow::Continue(())
    }

    async fn send_command(
        &mut self,
        command: CallCommand,
        early_open: Option<EarlyOpenSpec>,
        reply: oneshot::Sender<Result<OwnerResult, String>>,
    ) -> Step {
        let req_id = command.request_id().to_owned();
        self.pending.retain(|_, cmd| !cmd.reply.is_closed());
        if reply.is_closed() {
            return ControlFlow::Continue(());
        }
        if self.pending.len() >= 64 || self.pending.contains_key(&req_id) {
            let code = if self.pending.contains_key(&req_id) {
                "duplicate_request"
            } else {
                "too_many_pending_commands"
            };
            let _ = reply.send(Err(code.into()));
            return ControlFlow::Continue(());
        }

        // Stop speculative pre-connect warmers for the call being ended, but keep
        // `owner_tokens` and any in-flight attach intact until the server confirms
        // via `CallEvent::State` (a `Cancel` can be rejected as `Stale` if the peer
        // answered concurrently, in which case the connected call still needs its
        // owner token to attach media).
        let ending_call = match &command {
            CallCommand::Cancel { call_id, .. }
            | CallCommand::Hangup { call_id, .. }
            | CallCommand::Reject { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        };
        if let Some(call_id) = ending_call {
            if self
                .prewarm
                .as_ref()
                .is_some_and(|w| w.call_id.as_deref() == Some(call_id))
            {
                PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
            }
            if self
                .early_camera
                .as_ref()
                .is_some_and(|e| e.call_id.as_deref() == Some(call_id))
            {
                self.camera.retire_early(self.early_camera.take());
            }
        }

        let target_call_id = match &command {
            CallCommand::Answer { call_id, .. } => Some(call_id.clone()),
            _ => None,
        };
        let can_acquire_media = early_open.is_some();

        if let Some(spec) =
            early_open.filter(|_| self.active_media.is_none() && self.attaching.is_none())
        {
            if spec.prewarm_audio {
                let opts = audio_options(&spec.devices);
                let keep_existing = self
                    .prewarm
                    .as_ref()
                    .is_some_and(|w| w.opts == opts && w.call_id == target_call_id);
                if keep_existing {
                    if let Some(w) = self.prewarm.as_mut() {
                        w.request_id = req_id.clone();
                        w.deadline = Some(tokio::time::Instant::now() + PREWARM_DEADLINE);
                    }
                } else {
                    PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
                    self.prewarm = Some(PrewarmAudio::start(
                        req_id.clone(),
                        target_call_id.clone(),
                        opts,
                        Some(tokio::time::Instant::now() + PREWARM_DEADLINE),
                        &mut self.audio_tasks,
                    ));
                }
            } else {
                PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
            }

            if spec.early_camera {
                let keep_existing = self.early_camera.as_ref().is_some_and(|e| {
                    e.camera_device_id == spec.devices.camera_device_id
                        && e.call_id == target_call_id
                });
                if keep_existing {
                    if let Some(e) = self.early_camera.as_mut() {
                        e.request_id = Some(req_id.clone());
                        e.deadline = Some(tokio::time::Instant::now() + PREWARM_DEADLINE);
                    }
                } else {
                    self.camera.retire_early(self.early_camera.take());
                    self.early_camera = Some(self.camera.start_early(
                        Some(req_id.clone()),
                        target_call_id.clone(),
                        spec.devices.camera_device_id.clone(),
                        Some(tokio::time::Instant::now() + PREWARM_DEADLINE),
                        self.ffmpeg.clone(),
                    ));
                }
            } else {
                self.camera.retire_early(self.early_camera.take());
            }
        }

        if let Err(error) = send_json(&mut self.control.socket, &command).await {
            if self
                .prewarm
                .as_ref()
                .is_some_and(|w| w.request_id == req_id)
            {
                PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
            }
            if self
                .early_camera
                .as_ref()
                .is_some_and(|e| e.request_id.as_deref() == Some(req_id.as_str()))
            {
                self.camera.retire_early(self.early_camera.take());
            }
            let _ = reply.send(Err(error.to_string()));
            return ControlFlow::Break(Some("closed".to_string()));
        }
        self.pending.insert(
            req_id,
            PendingCommand {
                reply,
                can_acquire_media,
                target_call_id,
            },
        );
        ControlFlow::Continue(())
    }

    fn set_local_camera(&mut self, enabled: bool, reply: MediaReply) {
        if let Some(state) = self.active_media.as_mut() {
            state.camera_enabled = enabled && state.call_type == CallType::Video;
            if !state.camera_enabled {
                self.camera.retire_early(self.early_camera.take());
                self.camera.stop(Some(state));
                let _ = reply.send(Ok(()));
            } else {
                self.camera.adopt_early_or_start(
                    state,
                    &mut self.early_camera,
                    self.ffmpeg.clone(),
                    Some(reply),
                );
            }
        } else if let Some(task) = self.attaching.as_mut() {
            task.request.initial_camera_enabled =
                enabled && task.request.call_type == CallType::Video;
            if !task.request.initial_camera_enabled {
                self.camera.retire_early(self.early_camera.take());
            }
            let _ = reply.send(Ok(()));
        } else {
            let _ = reply.send(Ok(()));
        }
    }

    fn switch_devices(&mut self, selection: DeviceSelection, reply: MediaReply) {
        if let Some(state) = self.active_media.as_mut() {
            if state.devices.camera_device_id != selection.camera_device_id {
                self.camera.retire_early(self.early_camera.take());
            }
            switch_media_devices(
                state,
                selection,
                reply,
                &mut self.audio_tasks,
                &mut self.camera,
                self.ffmpeg.clone(),
            );
        } else if let Some(task) = self.attaching.as_mut() {
            if let Some((_, old_reply)) = task.switch.replace((selection, reply)) {
                let _ = old_reply.send(Err("superseded".into()));
            }
        } else {
            // Update early camera / audio pre-warm if user switches devices while ringing.
            if let Some(early) = self.early_camera.as_ref() {
                if early.camera_device_id != selection.camera_device_id {
                    let req_id = early.request_id.clone();
                    let cid = early.call_id.clone();
                    let deadline = early.deadline;
                    self.camera.retire_early(self.early_camera.take());
                    self.early_camera = Some(self.camera.start_early(
                        req_id,
                        cid,
                        selection.camera_device_id.clone(),
                        deadline,
                        self.ffmpeg.clone(),
                    ));
                }
            }
            if let Some(warm) = self.prewarm.as_ref() {
                let opts = audio_options(&selection);
                if warm.opts != opts {
                    let req_id = warm.request_id.clone();
                    let cid = warm.call_id.clone();
                    let deadline = warm.deadline;
                    PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
                    self.prewarm = Some(PrewarmAudio::start(
                        req_id,
                        cid,
                        opts,
                        deadline,
                        &mut self.audio_tasks,
                    ));
                }
            }
            let _ = reply.send(Ok(()));
        }
    }

    fn stop_local_media(&mut self, call_id: Option<String>) {
        let scope_matches = |cid: Option<&str>| call_id.is_none() || call_id.as_deref() == cid;
        if let Some(cid) = call_id.as_deref() {
            if self
                .prewarm
                .as_ref()
                .is_some_and(|w| w.call_id.as_deref() == Some(cid))
            {
                PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
            }
            if self
                .early_camera
                .as_ref()
                .is_some_and(|e| e.call_id.as_deref() == Some(cid))
            {
                self.camera.retire_early(self.early_camera.take());
            }
            if self
                .attaching
                .as_ref()
                .is_some_and(|t| t.request.call_id == cid)
            {
                cancel_attach(&mut self.attaching, &mut self.audio_tasks, Ok(()));
            }
        } else {
            PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
            self.camera.retire_early(self.early_camera.take());
            cancel_attach(&mut self.attaching, &mut self.audio_tasks, Ok(()));
        }
        if self
            .active_media
            .as_ref()
            .is_some_and(|s| scope_matches(Some(s.call_id.as_str())))
        {
            self.audio_tasks.cancel_switch("closed");
            self.camera.stop(self.active_media.as_mut());
            if let Some(state) = self.active_media.as_mut() {
                state.stop_local_audio(&mut self.audio_tasks);
            }
        }
    }

    fn stop_media(&mut self, call_id: Option<String>) {
        if let Some(cid) = call_id.as_deref() {
            if self
                .prewarm
                .as_ref()
                .is_some_and(|w| w.call_id.as_deref() == Some(cid))
            {
                PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
            }
            if self
                .early_camera
                .as_ref()
                .is_some_and(|e| e.call_id.as_deref() == Some(cid))
            {
                self.camera.retire_early(self.early_camera.take());
            }
            if self
                .attaching
                .as_ref()
                .is_some_and(|t| t.request.call_id == cid)
            {
                cancel_attach(&mut self.attaching, &mut self.audio_tasks, Ok(()));
            }
            self.owner_tokens.remove(cid);
            for waiter in self.pending.values_mut() {
                if waiter.target_call_id.as_deref() == Some(cid) {
                    waiter.can_acquire_media = false;
                }
            }
            if self.active_media.as_ref().is_some_and(|s| s.call_id == cid) {
                self.audio_tasks.cancel_switch("closed");
                self.camera.stop(self.active_media.as_mut());
                if let Some(old) = self.active_media.take() {
                    old.close(&mut self.audio_tasks);
                }
            }
        } else {
            PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
            self.camera.retire_early(self.early_camera.take());
            cancel_attach(&mut self.attaching, &mut self.audio_tasks, Ok(()));
            self.audio_tasks.cancel_switch("closed");
            self.owner_tokens.clear();
            for waiter in self.pending.values_mut() {
                waiter.can_acquire_media = false;
            }
            self.camera.stop(self.active_media.as_mut());
            if let Some(old) = self.active_media.take() {
                old.close(&mut self.audio_tasks);
            }
        }
    }

    fn set_video_visible(&mut self, visible: bool, seq: Option<u64>) {
        let Some(became_visible) = self.video_visibility.apply(visible, seq) else {
            return;
        };
        if let Some(state) = self.active_media.as_mut() {
            state.video_visible = visible;
            if became_visible {
                state.video_in_flight_since = None;
                state.flush_video_frames(&self.channel, self.video_channel.as_ref());
            }
        } else if let Some(early) = self.early_camera.as_mut() {
            if became_visible {
                early.video_in_flight_since = None;
                early.flush_self_view(
                    self.video_visibility.is_visible(),
                    &self.channel,
                    self.video_channel.as_ref(),
                );
            }
        }
    }

    pub(super) fn on_control_event(&mut self, event: Result<CallEvent>) -> Step {
        let event = match event {
            Ok(event) => event,
            Err(error) => {
                debug_call(
                    "desktop-control",
                    format_args!("control socket closed: {error:#}"),
                );
                return ControlFlow::Break(Some("closed".to_string()));
            }
        };
        self.control.update(&event);
        self.settle_command_result(&event);
        self.stop_media_for_event(&event);
        self.route_media_event(&event);
        if let CallEvent::Offered { offer } = &event {
            let directive = self
                .call_alerts
                .prepare_incoming_offer(&self.endpoint.account, &offer.call_id);
            self.apply_audio_directive(directive);
        }
        if let Ok(value) = sanitized_event_value(&event) {
            if self
                .channel
                .send(DesktopCallPacket::Event { event: value })
                .is_err()
            {
                return ControlFlow::Break(None);
            }
        }
        ControlFlow::Continue(())
    }

    fn settle_command_result(&mut self, event: &CallEvent) {
        if let CallEvent::CommandResult {
            request_id,
            status,
            call_id,
            owner_token,
            code,
        } = event
        {
            let waiter = self.pending.remove(request_id);
            let accepted = matches!(
                status,
                CallCommandStatus::Accepted | CallCommandStatus::Replayed
            );
            let can_acquire_media = waiter
                .as_ref()
                .is_some_and(|w| w.can_acquire_media && !w.reply.is_closed());
            if accepted && can_acquire_media {
                if let (Some(cid), Some(token)) = (call_id.as_ref(), owner_token.as_ref()) {
                    self.owner_tokens.insert(cid.clone(), token.clone());
                }
            }
            if let Some(warm) = self
                .prewarm
                .as_mut()
                .filter(|w| w.request_id == *request_id)
            {
                if accepted && can_acquire_media && call_id.is_some() && owner_token.is_some() {
                    warm.call_id.clone_from(call_id);
                    warm.deadline = None;
                } else {
                    PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
                }
            }
            if let Some(early) = self
                .early_camera
                .as_mut()
                .filter(|e| e.request_id.as_deref() == Some(request_id.as_str()))
            {
                if accepted && can_acquire_media && call_id.is_some() && owner_token.is_some() {
                    early.call_id.clone_from(call_id);
                    early.deadline = None;
                } else {
                    self.camera.retire_early(self.early_camera.take());
                }
            }
            if let Some(PendingCommand { reply, .. }) = waiter {
                if !accepted {
                    let err_code = serde_json::to_value(code)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_else(|| "request_failed".into());
                    let _ = reply.send(Err(err_code));
                } else {
                    let _ = reply.send(Ok(OwnerResult {
                        call_id: call_id.clone(),
                        owner_token: owner_token.clone(),
                    }));
                }
            }
        }
    }

    fn stop_media_for_event(&mut self, event: &CallEvent) {
        // Enforce hardware and media teardown directly in Rust, scoped to call_id
        // so a stale event for an older call never kills a newer call's pre-warm.
        match event {
            CallEvent::State { call }
                if !call.owned_by_this_client
                    || matches!(
                        call.state,
                        CallState::Ending | CallState::Ended | CallState::Uncertain
                    ) =>
            {
                if self
                    .prewarm
                    .as_ref()
                    .is_some_and(|w| w.call_id.as_deref() == Some(call.call_id.as_str()))
                {
                    PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
                }
                if self
                    .early_camera
                    .as_ref()
                    .is_some_and(|e| e.call_id.as_deref() == Some(call.call_id.as_str()))
                {
                    self.camera.retire_early(self.early_camera.take());
                }
                if !call.owned_by_this_client || call.state != CallState::Ending {
                    self.owner_tokens.remove(&call.call_id);
                }
                if self
                    .attaching
                    .as_ref()
                    .is_some_and(|task| task.request.call_id == call.call_id)
                {
                    cancel_attach(&mut self.attaching, &mut self.audio_tasks, Ok(()));
                }
                if self
                    .active_media
                    .as_ref()
                    .is_some_and(|m| m.call_id == call.call_id)
                {
                    self.audio_tasks.cancel_switch("closed");
                    self.camera.stop(self.active_media.as_mut());
                    if let Some(state) = self.active_media.as_mut() {
                        state.stop_local_audio(&mut self.audio_tasks);
                    }
                    if !call.owned_by_this_client || call.state != CallState::Ending {
                        if let Some(old) = self.active_media.take() {
                            old.close(&mut self.audio_tasks);
                        }
                    }
                }
            }
            CallEvent::Availability { availability }
                if !availability.busy || !availability.owned_by_this_client =>
            {
                PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
                self.camera.retire_early(self.early_camera.take());
                self.owner_tokens.clear();
                cancel_attach(&mut self.attaching, &mut self.audio_tasks, Ok(()));
                self.audio_tasks.cancel_switch("closed");
                self.camera.stop(self.active_media.as_mut());
                if let Some(old) = self.active_media.take() {
                    old.close(&mut self.audio_tasks);
                }
            }
            _ => {}
        }
    }

    fn route_media_event(&mut self, event: &CallEvent) {
        if let Some(state) = self.active_media.as_mut() {
            let call_id = state.call_id.clone();
            if let Some(track_id) = apply_receive_event(
                &mut state.media.receive,
                &mut state.media.receive_video,
                &call_id,
                event,
                &self.channel,
            ) {
                state.track_levels.remove(&track_id);
            }
            if let CallEvent::State { call } = event {
                if call.call_id == call_id {
                    let _ = state.media.receive.roster(call);
                    state.media.receive_video.roster(call);
                }
            }
            if let Ok((_, video_send_changed)) =
                state.media.synchronize_tracks(&self.control, &call_id)
            {
                if video_send_changed {
                    self.camera.adopt_early_or_start(
                        state,
                        &mut self.early_camera,
                        self.ffmpeg.clone(),
                        None,
                    );
                }
            }
        } else if let Some(task) = self.attaching.as_mut() {
            task.buffer_track_event(event);
        }
    }

    pub(super) fn apply_audio_directive(
        &mut self,
        next: crate::call_notifications::AccountCallAudioDirective,
    ) {
        if next != self.last_audio_directive {
            self.pending_alert_deadline = match (&next.mode, &next.call_id) {
                (crate::call_notifications::CallAlertMode::Pending, Some(call_id)) => Some((
                    call_id.clone(),
                    tokio::time::Instant::now() + Duration::from_millis(1500),
                )),
                _ => None,
            };
            self.last_audio_directive = next.clone();
            let _ = self.channel.send(DesktopCallPacket::OsCallAlert {
                call_id: next.call_id,
                mode: next.mode,
            });
        }
    }

    pub(super) async fn shutdown(mut self, disconnect_code: Option<String>) {
        PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
        self.camera.retire_early(self.early_camera.take());
        cancel_attach(
            &mut self.attaching,
            &mut self.audio_tasks,
            disconnect_code.clone().map_or(Ok(()), Err),
        );
        self.audio_tasks.cancel_switch("closed");
        self.camera.stop(self.active_media.as_mut());
        if let Some(old) = self.active_media.take() {
            old.close(&mut self.audio_tasks);
        }
        if let Some(retiring) = self.camera.retiring.take() {
            let _ = timeout(TEARDOWN_TIMEOUT, retiring).await;
        }
        self.audio_tasks.wait_retiring().await;
        for (_, waiter) in self.pending.drain() {
            let _ = waiter.reply.send(Err("closed".into()));
        }
        self.control.close().await;
        if let Some(code) = disconnect_code {
            let _ = self.channel.send(DesktopCallPacket::Disconnected { code });
        }
    }
}
