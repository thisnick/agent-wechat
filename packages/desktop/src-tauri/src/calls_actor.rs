//! The steps of one account's call actor (`run_account_actor` in `calls.rs`):
//! the state it keeps, one method per `select!` branch and request, and teardown.
use super::*;
use std::ops::ControlFlow;

#[path = "calls_actor_media.rs"]
mod media;

/// Whether the actor loop goes on, or stops with the disconnect code to report.
pub(super) type Step = ControlFlow<Option<String>>;

/// What the account actor keeps between loop iterations. Fields drop in
/// declaration order, so they are listed in the reverse of their creation order
/// to drop as the locals and arguments they replaced did.
pub(super) struct AccountActor {
    pub(super) last_sounding_call_id: Option<String>,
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
        last_sounding_call_id: Option<String>,
    ) -> Self {
        Self {
            last_sounding_call_id,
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
        }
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

    fn start_attach(&mut self, request: Box<AttachMediaRequest>) {
        let call_id = request.call_id.clone();
        if self
            .active_media
            .as_ref()
            .is_some_and(|m| m.call_id == call_id)
        {
            let _ = request.reply.send(Ok(()));
            return;
        }
        if let Some(task) = self
            .attaching
            .as_mut()
            .filter(|task| task.request.call_id == call_id)
        {
            task.additional_replies.push(request.reply);
            return;
        }
        cancel_attach(
            &mut self.attaching,
            &mut self.audio_tasks,
            Err("superseded".into()),
        );
        self.audio_tasks.cancel_switch("superseded");
        self.camera.stop(self.active_media.as_mut());
        if let Some(old) = self.active_media.take() {
            old.close(&mut self.audio_tasks);
        }
        let Some(owner_token) = self.owner_tokens.get(&call_id).cloned() else {
            let _ = self.channel.send(DesktopCallPacket::MediaError {
                code: "media_attach_failed".into(),
                message: Some("missing_owner_token".into()),
            });
            let _ = request.reply.send(Err("missing_owner_token".into()));
            return;
        };
        let audio_format = match AudioFormat::new(
            self.control.format.sample_rate,
            self.control.format.channels,
            self.control.format.frame_ms,
        ) {
            Ok(fmt) => fmt,
            Err(error) => {
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "unsupported".into(),
                    message: Some(error.to_string()),
                });
                let _ = request.reply.send(Err("unsupported".into()));
                return;
            }
        };
        let audio_opts = audio_options(&request.devices);
        let warm = PrewarmAudio::take_matching(
            &mut self.prewarm,
            &call_id,
            &audio_opts,
            &mut self.audio_tasks,
        );
        let prev_audio_retiring = self.audio_tasks.retiring.take();
        let AttachAudioStartup {
            cancel: audio_cancel,
            handle: audio_handle,
            result: audio_result,
        } = spawn_attach_audio(warm, prev_audio_retiring, audio_opts);
        let client_id = self.control.client_id.clone();
        let control_format = self.control.format;
        let endpoint_clone = self.endpoint.clone();
        let attach_call_id = call_id.clone();
        let media_handle = AbortOnDropHandle::new(tokio::spawn(async move {
            MediaClient::attach_passthrough_parts(
                &endpoint_clone,
                &client_id,
                control_format,
                &attach_call_id,
                &owner_token,
            )
            .await
        }));
        self.attaching = Some(PendingAttachTask {
            request,
            audio_format,
            media_handle: Some(media_handle),
            media_result: None,
            audio_cancel,
            audio_handle,
            audio_result,
            switch: None,
            additional_replies: Vec::new(),
            pending_track_events: VecDeque::new(),
        });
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

    fn set_early_camera(
        &mut self,
        call_id: String,
        enabled: bool,
        devices: DeviceSelection,
        reply: MediaReply,
    ) {
        if self
            .active_media
            .as_ref()
            .is_some_and(|s| s.call_id == call_id)
        {
            let _ = reply.send(Ok(()));
            return;
        }
        if let Some(task) = self
            .attaching
            .as_mut()
            .filter(|t| t.request.call_id == call_id)
        {
            task.request.initial_camera_enabled =
                enabled && task.request.call_type == CallType::Video;
        }
        if !enabled {
            if self
                .early_camera
                .as_ref()
                .is_some_and(|e| e.call_id.as_deref().is_none_or(|id| id == call_id))
            {
                self.camera.retire_early(self.early_camera.take());
            }
            let _ = reply.send(Ok(()));
        } else {
            // Refuse stale enable requests once the call has ended, lost ownership,
            // or another call owns active media so the webcam can never leak open.
            let call_is_preconnected_video = self.active_media.is_none()
                && self.attaching.as_ref().is_none_or(|t| {
                    t.request.call_id == call_id && t.request.call_type == CallType::Video
                })
                && self.control.call.as_ref().is_some_and(|c| {
                    c.call_id == call_id
                        && c.owned_by_this_client
                        && c.call_type == CallType::Video
                        && matches!(
                            c.state,
                            CallState::Dialing | CallState::Ringing | CallState::Connecting
                        )
                });
            if !call_is_preconnected_video {
                let _ = reply.send(Ok(()));
                return;
            }
            let already_matching = self.early_camera.as_ref().is_some_and(|e| {
                e.call_id.as_deref() == Some(call_id.as_str())
                    && e.camera_device_id == devices.camera_device_id
            });
            if !already_matching {
                self.camera.retire_early(self.early_camera.take());
                self.early_camera = Some(self.camera.start_early(
                    None,
                    Some(call_id),
                    devices.camera_device_id,
                    None,
                    self.ffmpeg.clone(),
                ));
            }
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

    pub(super) fn alert_sounding(&mut self, next: Option<String>) {
        if next != self.last_sounding_call_id {
            self.last_sounding_call_id = next.clone();
            let _ = self
                .channel
                .send(DesktopCallPacket::OsCallAlert { call_id: next });
        }
    }

    pub(super) fn expire_prewarm(&mut self) {
        let now = tokio::time::Instant::now();
        if self
            .prewarm
            .as_ref()
            .and_then(|w| w.deadline)
            .is_some_and(|d| d <= now)
        {
            PrewarmAudio::stop(self.prewarm.take(), &mut self.audio_tasks);
        }
        if self
            .early_camera
            .as_ref()
            .and_then(|e| e.deadline)
            .is_some_and(|d| d <= now)
        {
            self.camera.retire_early(self.early_camera.take());
        }
    }

    pub(super) fn on_prewarm_opened(
        &mut self,
        opened: Result<Result<LocalAudio>, tokio::task::JoinError>,
    ) {
        match opened {
            Ok(Ok(audio)) if self.active_media.is_none() => {
                if let Some(warm) = self.prewarm.as_mut() {
                    warm.audio = WarmAudio::Ready(audio);
                }
            }
            Ok(Ok(audio)) => {
                self.audio_tasks.retire_audio(Some(audio));
                self.prewarm = None;
            }
            _ => {
                // Attach retries cold if pre-warm could not acquire a device.
                self.prewarm = None;
            }
        }
    }

    pub(super) fn on_early_camera_opened(
        &mut self,
        early_res: Result<Result<LocalCameraCapture>, tokio::task::JoinError>,
    ) {
        match early_res {
            Ok(Ok(capture)) if self.active_media.is_none() => {
                if let Some(early) = self.early_camera.as_mut() {
                    early.state = EarlyCameraState::Ready(Box::new(capture));
                }
            }
            Ok(Ok(capture)) => {
                self.camera.retire_capture(Some(capture));
                self.early_camera = None;
            }
            Ok(Err(error)) => {
                self.early_camera = None;
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "camera_unavailable".into(),
                    message: Some(error.to_string()),
                });
            }
            Err(_) => {
                self.early_camera = None;
            }
        }
    }

    pub(super) fn on_attach_step(&mut self, step: AttachStep) {
        if let Some(task) = self.attaching.as_mut() {
            match step {
                AttachStep::Media(res) => task.media_result = Some(*res),
                AttachStep::Audio(res) => task.audio_result = Some(res),
            }
            if task.has_pending_work() {
                return;
            }
        }
        let Some(task) = self.attaching.take() else {
            return;
        };
        self.finish_attach(task);
    }

    fn finish_attach(&mut self, mut task: PendingAttachTask) {
        let media_res = task
            .media_result
            .take()
            .unwrap_or_else(|| Err(anyhow::anyhow!("media attach missing")));
        let audio_res = task
            .audio_result
            .take()
            .unwrap_or_else(|| Err(anyhow::anyhow!("audio attach missing")));
        let AttachMediaRequest {
            call_id,
            call_type,
            initial_muted,
            initial_camera_enabled,
            devices,
            speaker_muted,
            reply,
        } = *task.request;
        if reply.is_closed() && task.additional_replies.iter().all(|r| r.is_closed()) {
            self.discard_attach(&call_id, media_res, audio_res);
            return;
        }
        let replies = std::iter::once(reply).chain(task.additional_replies);
        let mut media = match media_res {
            Ok(media) => media,
            Err(error) => {
                if self
                    .early_camera
                    .as_ref()
                    .is_some_and(|e| e.call_id.as_deref() == Some(call_id.as_str()))
                {
                    self.camera.retire_early(self.early_camera.take());
                }
                if let Ok(audio) = audio_res {
                    self.audio_tasks.retire_audio(Some(audio));
                }
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "media_attach_failed".into(),
                    message: Some(error.to_string()),
                });
                for r in replies {
                    let _ = r.send(Err("media_attach_failed".into()));
                }
                if let Some((_, switch_reply)) = task.switch {
                    let _ = switch_reply.send(Err("media_attach_failed".into()));
                }
                return;
            }
        };
        let local_audio = audio_res;
        let _ = media.synchronize_tracks(&self.control, &call_id);
        replay_pending_track_events(
            task.pending_track_events,
            &mut media.receive,
            &mut media.receive_video,
            &call_id,
            &self.channel,
        );
        if let Some(call) = self.control.call.as_ref().filter(|c| c.call_id == call_id) {
            let _ = media.receive.roster(call);
            media.receive_video.roster(call);
        }
        let _ = self.channel.send(DesktopCallPacket::TracksSynced {
            tracks: all_media_tracks(&media),
        });
        let local_audio = match local_audio {
            Ok(mut audio) => {
                // Do not transmit samples captured during signaling or attachment.
                audio.discard_capture();
                Some(audio)
            }
            Err(error) => {
                let _ = self.channel.send(DesktopCallPacket::MediaError {
                    code: "microphone_unavailable".into(),
                    message: Some(error.to_string()),
                });
                None
            }
        };
        let state = self.active_media.insert(ActiveMediaState {
            call_id,
            call_type,
            media,
            audio_format: task.audio_format,
            local_audio,
            local_video: None,
            video_gen: 0,
            active_camera_id: None,
            active_video_format: None,
            devices,
            muted: initial_muted,
            camera_enabled: initial_camera_enabled && call_type == CallType::Video,
            speaker_muted,
            local_media_stopped: false,
            mic_level: SignalLevel::default(),
            speaker_level: SignalLevel::default(),
            track_levels: BTreeMap::new(),
            last_sent_levels: None,
            last_local_jpeg: None,
            pending_local_jpeg: None,
            video_visible: self.video_visibility.is_visible(),
            video_in_flight_since: None,
        });
        for r in replies {
            let _ = r.send(Ok(()));
        }
        if let Some((selection, switch_reply)) = task.switch {
            let camera_changed = state.devices.camera_device_id != selection.camera_device_id;
            if camera_changed {
                self.camera.retire_early(self.early_camera.take());
            }
            switch_media_devices(
                state,
                selection,
                switch_reply,
                &mut self.audio_tasks,
                &mut self.camera,
                self.ffmpeg.clone(),
            );
            // If the mid-attach switch only changed audio devices, still adopt/start video.
            if !camera_changed {
                self.camera.adopt_early_or_start(
                    state,
                    &mut self.early_camera,
                    self.ffmpeg.clone(),
                    None,
                );
            }
        } else {
            // Seamlessly hand off ringing Stage 1 camera into connected Stage 2 without reopening.
            self.camera.adopt_early_or_start(
                state,
                &mut self.early_camera,
                self.ffmpeg.clone(),
                None,
            );
        }
    }

    /// Release what an attach acquired after everyone waiting for it left.
    fn discard_attach(
        &mut self,
        call_id: &str,
        media_res: Result<MediaClient>,
        audio_res: Result<LocalAudio>,
    ) {
        if self
            .early_camera
            .as_ref()
            .is_some_and(|e| e.call_id.as_deref() == Some(call_id))
        {
            self.camera.retire_early(self.early_camera.take());
        }
        if let Ok(mut media) = media_res {
            tokio::spawn(async move {
                let _ = timeout(Duration::from_secs(2), media.socket.close(None)).await;
            });
        }
        if let Ok(audio) = audio_res {
            self.audio_tasks.retire_audio(Some(audio));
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
