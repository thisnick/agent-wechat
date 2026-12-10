//! The steps of the foreground session actor that `run_foreground` in
//! `calls_cli_session.rs` runs: one `select!` loop whose branches call the
//! handlers here. Start-up and teardown are in `calls_cli_session_lifecycle.rs`.
use super::*;

/// What every step of the session loop reads and never changes.
pub(super) struct SessionEnv<'a> {
    pub(super) remote: &'a Remote,
    pub(super) options: &'a SessionRunOptions,
    pub(super) session_dir: &'a Path,
    pub(super) account: &'a str,
    pub(super) endpoint: &'a str,
    pub(super) receive_codec: CallVideoCodec,
    pub(super) audio_format: AudioFormat,
    pub(super) bus: &'a Arc<SharedEventBus>,
    pub(super) parent: Option<&'a ParentWatch>,
}

/// What the session loop keeps between iterations. Fields drop in declaration
/// order, so they are listed in the reverse of their creation order to drop as
/// the locals they replaced did.
pub(super) struct SessionState {
    pub(super) last_wav_flush: Instant,
    pub(super) last_stats_emitted: Instant,
    pub(super) rec_jobs: RecordingJobs,
    pub(super) last_recording: Option<RecordingReport>,
    pub(super) last_media_report: Option<MediaInspectionReport>,
    pub(super) waiting_offer: Option<WaitingPendingOffer>,
    pub(super) pending: HashMap<String, PendingRequest>,
    pub(super) active_call: Option<ActiveSessionCall>,
    pub(super) current_video_source: CameraSource,
    pub(super) startup_ready_error: Option<String>,
    pub(super) ready_scope: Option<CallReadyScope>,
    pub(super) desired_ready: bool,
}

impl SessionState {
    pub(super) fn new(
        desired_ready: bool,
        current_video_source: CameraSource,
        rec_jobs: RecordingJobs,
    ) -> Self {
        Self {
            desired_ready,
            ready_scope: None,
            startup_ready_error: None,
            current_video_source,
            active_call: None,
            pending: HashMap::new(),
            waiting_offer: None,
            last_media_report: None,
            last_recording: None,
            rec_jobs,
            last_stats_emitted: Instant::now(),
            last_wav_flush: Instant::now(),
        }
    }
}

/// Why the session loop stopped and whom to tell.
pub(super) struct SessionStop {
    pub(super) reason: Option<String>,
    pub(super) hangup: bool,
    pub(super) reply: Option<oneshot::Sender<Result<Value>>>,
    pub(super) flushed: Option<oneshot::Receiver<()>>,
}

impl SessionStop {
    pub(super) fn new() -> Self {
        Self {
            reason: None,
            hangup: true,
            reply: None,
            flushed: None,
        }
    }
}

/// The channels, timers and signals the session loop waits on.
pub(super) struct SessionWakeups {
    pub(super) cmd_rx: mpsc::Receiver<EngineCommand>,
    pub(super) rec_done_rx: mpsc::UnboundedReceiver<FinishedRecording>,
    pub(super) shutdown_rx: watch::Receiver<bool>,
    pub(super) audio_tick: tokio::time::Interval,
    pub(super) housekeep_tick: tokio::time::Interval,
    #[cfg(unix)]
    pub(super) sigterm: tokio::signal::unix::Signal,
}

impl SessionWakeups {
    pub(super) fn new(
        cmd_rx: mpsc::Receiver<EngineCommand>,
        rec_done_rx: mpsc::UnboundedReceiver<FinishedRecording>,
        shutdown_rx: watch::Receiver<bool>,
        frame_ms: u16,
    ) -> Result<Self> {
        let mut audio_tick = tokio::time::interval(Duration::from_millis(u64::from(frame_ms)));
        audio_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut housekeep_tick = tokio::time::interval(Duration::from_millis(100));
        housekeep_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        Ok(Self {
            cmd_rx,
            rec_done_rx,
            shutdown_rx,
            audio_tick,
            housekeep_tick,
            #[cfg(unix)]
            sigterm: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?,
        })
    }
}

/// Run the session until a stop request, signal, idle timeout, signal
/// registration error or control socket failure, which is the inner result.
/// The caller returns an outer error at once, without its teardown; only
/// resolving the media endpoint fails that way.
pub(super) async fn run_session_loop(
    env: &SessionEnv<'_>,
    control: &mut Control,
    audio_io: &mut CallAudioIo,
    state: &mut SessionState,
    wakeups: &mut SessionWakeups,
    stop: &mut SessionStop,
) -> Result<Result<()>> {
    let bus = env.bus;
    let mut ctrl_c = match crate::ctrl_c::CtrlC::register() {
        Ok(listener) => listener,
        Err(err) => return Ok(Err(err.into())),
    };
    let loop_result = loop {
        match ctrl_c.check() {
            Ok(true) => {
                stop.reason = Some("sigint".into());
                break Ok(());
            }
            Ok(false) => {}
            Err(err) => break Err(err.into()),
        }
        attach_connected_media(env, control, audio_io, state).await?;
        sync_media_tracks(control, audio_io, state);
        promote_waiting_offer(control, state).await;
        match ctrl_c.check() {
            Ok(true) => {
                stop.reason = Some("sigint".into());
                break Ok(());
            }
            Ok(false) => {}
            Err(err) => break Err(err.into()),
        }

        #[cfg(unix)]
        let term_fut = wakeups.sigterm.recv();
        #[cfg(windows)]
        let term_fut = std::future::pending::<Option<()>>();

        tokio::select! {
            result = &mut ctrl_c => {
                match result {
                    Ok(()) => {
                        stop.reason = Some("sigint".into());
                        break Ok(());
                    }
                    Err(err) => break Err(err.into()),
                }
            }
            _ = term_fut => {
                stop.reason = Some("sigterm".into());
                break Ok(());
            }
            _ = wakeups.shutdown_rx.changed() => {
                if *wakeups.shutdown_rx.borrow() {
                    stop.reason = Some("stdin_eof".into());
                    break Ok(());
                }
            }
            Some(eng_cmd) = wakeups.cmd_rx.recv() => {
                if run_engine_command(env, control, audio_io, state, eng_cmd, stop).await {
                    break Ok(());
                }
            }
            Some(finished) = wakeups.rec_done_rx.recv() => {
                bus.touch_activity();
                state.rec_jobs.complete(finished, &mut state.active_call, bus, &mut state.last_recording);
            }
            event = control.next_event() => {
                if let Err(err) = apply_control_event(event, env, control, audio_io, state).await {
                    break Err(err);
                }
            }
            media_msg = next_active_media(&mut state.active_call) => {
                let Some(call) = state.active_call.as_mut() else { continue; };
                handle_media_message(media_msg, call, control, audio_io, bus);
            }
            _ = wakeups.audio_tick.tick() => {
                on_audio_tick(state, audio_io, env.audio_format, bus).await;
            }
            _ = wakeups.housekeep_tick.tick() => {
                if let Some(reason) = housekeep(env, control, state) {
                    stop.reason = Some(reason.into());
                    break Ok(());
                }
            }
        }
    };
    Ok(loop_result)
}

/// Check if active call reached Connected and needs /media attachment.
async fn attach_connected_media(
    env: &SessionEnv<'_>,
    control: &mut Control,
    audio_io: &mut CallAudioIo,
    state: &mut SessionState,
) -> Result<()> {
    let bus = env.bus;
    let Some(call) = state.active_call.as_mut() else {
        return Ok(());
    };
    let connected = control
        .call
        .as_ref()
        .is_some_and(|v| v.call_id == call.call_id && v.state == CallState::Connected);
    if !(connected
        && call.media.is_none()
        && call.media_closed_at.is_none()
        && !call.media_attach_failed
        && !call.stopping)
    {
        return Ok(());
    }
    let ep = endpoint(env.remote)?;
    let client_id = control.client_id.clone();
    let fmt = control.format;
    match MediaClient::attach_parts(&ep, &client_id, fmt, &call.call_id, &call.owner_token)
        .await
        .map_err(map_client_error)
    {
        Ok(mut attached) => {
            if let Some(view) = control.call.as_ref().filter(|v| v.call_id == call.call_id) {
                let _ = attached.receive.roster(view);
                attached.receive_video.roster(view);
                call.inspector.apply_roster(view);
            }
            call.inspector
                .sync_send_tracks(&attached.send_track, attached.video_send_track.as_ref());
            for track in control.tracks.values() {
                if track.direction() == CallTrackDirection::Receive {
                    call.inspector.upsert_receive_track(track);
                }
            }
            for rvt in attached.receive_video.tracks().values() {
                call.inspector.upsert_receive_track(&rvt.track);
            }
            audio_io.discard_capture();
            let send_tracks_json: Vec<Value> = std::iter::once(&attached.send_track)
                .chain(attached.video_send_track.iter())
                .filter_map(|t| serde_json::to_value(t).ok())
                .collect();
            let rx_video_tracks: Vec<Value> = attached
                .receive_video
                .tracks()
                .values()
                .filter_map(|t| serde_json::to_value(&t.track).ok())
                .collect();
            call.media = Some(attached);
            bus.emit(json!({
                "type": "media.attached",
                "callId": call.call_id,
                "sendTracks": send_tracks_json,
                "receiveVideoTracks": rx_video_tracks,
            }));
            // Start local video capture if camera is enabled.
            if call.camera_enabled && call.video_allowed {
                if let Err(err) =
                    start_session_video_capture(call, &state.current_video_source, control, bus)
                        .await
                {
                    bus.emit(json!({
                        "type": "session.error",
                        "message": format!("camera startup failed: {err}"),
                    }));
                }
            }
        }
        Err(err) => {
            bus.emit(json!({
                "type": "session.error",
                "message": format!("media attachment failed: {err}"),
            }));
            call.media_closed_at = Some(Instant::now());
            call.media_closed_err = Some(err.to_string());
        }
    }
    Ok(())
}

/// Sync tracks if media is attached.
fn sync_media_tracks(control: &Control, audio_io: &mut CallAudioIo, state: &mut SessionState) {
    if let Some(call) = state.active_call.as_mut() {
        if let Some(media) = call.media.as_mut() {
            if let Ok((audio_changed, video_changed)) =
                media.synchronize_tracks(control, &call.call_id)
            {
                if audio_changed {
                    audio_io.discard_capture();
                }
                call.inspector
                    .sync_send_tracks(&media.send_track, media.video_send_track.as_ref());
                if video_changed && call.camera_enabled {
                    if let Some(cap) = call.video_capture.as_mut() {
                        let _ = cap.request_keyframe();
                    }
                }
            }
        }
    }
}

/// Handle waiting pending offer promotion if `control.offer` is now available.
async fn promote_waiting_offer(control: &mut Control, state: &mut SessionState) {
    let Some(staged) = state.waiting_offer.take() else {
        return;
    };
    if let Some(offer) = control
        .offer
        .as_ref()
        .filter(|o| o.call_id == staged.call_id)
        .cloned()
    {
        let is_video = offer.call_type == CallType::Video && control.capabilities.direct_video;
        let camera_enabled = is_video && !staged.camera_off && !state.current_video_source.is_off();
        let rid = request_id();
        let cmd = CallCommand::Answer {
            request_id: rid.clone(),
            call_id: offer.call_id,
            expected_revision: offer.revision,
            camera_enabled: (offer.call_type == CallType::Video).then_some(camera_enabled),
            muted: staged.muted.then_some(true),
        };
        match send_json(&mut control.socket, &cmd).await {
            Ok(()) => {
                state.pending.insert(
                    rid,
                    PendingRequest {
                        kind: PendingKind::Answer {
                            video_allowed: is_video,
                            muted: staged.muted,
                            camera_enabled,
                        },
                        event_seq_before: staged.event_seq_before,
                        reply: Some(staged.reply),
                        sent_at: Instant::now(),
                    },
                );
            }
            Err(err) => {
                let _ = staged.reply.send(Err(err));
            }
        }
    } else if Instant::now() >= staged.deadline
        || control
            .pending_offer
            .as_ref()
            .is_none_or(|o| o.call_id != staged.call_id)
    {
        let _ = staged.reply.send(Err(anyhow!(
            "offer_expired: the selected call ended or was replaced"
        )));
    } else {
        state.waiting_offer = Some(staged);
    }
}

/// Run one IPC or stdio command; `true` when it was `stop`.
async fn run_engine_command(
    env: &SessionEnv<'_>,
    control: &mut Control,
    audio_io: &mut CallAudioIo,
    state: &mut SessionState,
    eng_cmd: EngineCommand,
    stop: &mut SessionStop,
) -> bool {
    env.bus.touch_activity();
    let op = eng_cmd
        .request
        .get("op")
        .and_then(Value::as_str)
        .unwrap_or("");
    if op == "stop" {
        stop.hangup = eng_cmd
            .request
            .get("hangup")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        stop.reason = Some("requested".into());
        stop.reply = Some(eng_cmd.reply);
        stop.flushed = eng_cmd.flushed;
        return true;
    }
    let ctx = CommandContext {
        options: env.options,
        session_dir: env.session_dir,
        account: env.account,
        endpoint: env.endpoint,
        receive_codec: env.receive_codec,
        audio_format: env.audio_format,
        bus: env.bus,
        control,
        audio_io,
        current_video_source: &mut state.current_video_source,
        desired_ready: &mut state.desired_ready,
        ready_scope: &mut state.ready_scope,
        startup_ready_error: &state.startup_ready_error,
        active_call: &mut state.active_call,
        pending: &mut state.pending,
        waiting_offer: &mut state.waiting_offer,
        last_media_report: &mut state.last_media_report,
        last_recording: &mut state.last_recording,
        rec_jobs: &mut state.rec_jobs,
    };
    handle_engine_command(ctx, eng_cmd.request, eng_cmd.reply).await;
    false
}

/// Publish and apply one control socket event; an error means the socket closed.
async fn apply_control_event(
    event: Result<CallEvent>,
    env: &SessionEnv<'_>,
    control: &mut Control,
    audio_io: &mut CallAudioIo,
    state: &mut SessionState,
) -> Result<()> {
    let bus = env.bus;
    let event = match event {
        Ok(ev) => ev,
        Err(err) => {
            bus.emit(json!({
                "type": "session.error",
                "message": format!("control socket closed: {err}"),
            }));
            return Err(err);
        }
    };
    bus.touch_activity();
    control.update(&event);
    bus.emit_call_event(&event);
    handle_control_event(&event, env, control, audio_io, state).await;
    Ok(())
}

fn handle_media_message(
    media_msg: Result<Message>,
    call: &mut ActiveSessionCall,
    control: &mut Control,
    audio_io: &mut CallAudioIo,
    bus: &SharedEventBus,
) {
    match media_msg {
        Ok(Message::Binary(bytes)) => receive_media_binary(&bytes, call, bus),
        Ok(Message::Text(text)) => receive_media_text(&text, call, control, audio_io, bus),
        Ok(_) => {}
        Err(err) => {
            call.media = None;
            call.video_capture.take();
            call.media_closed_at.get_or_insert_with(Instant::now);
            call.media_closed_err.get_or_insert_with(|| err.to_string());
            bus.emit(json!({
                "type": "media.detached",
                "callId": call.call_id,
                "reason": err.to_string(),
            }));
        }
    }
}

fn receive_media_binary(bytes: &[u8], call: &mut ActiveSessionCall, bus: &SharedEventBus) {
    match WireMediaFrame::decode(bytes) {
        Ok(wire) => {
            let now = Instant::now();
            if wire.kind == MediaPayloadKind::PcmS16le {
                if let Some(media) = call.media.as_mut() {
                    let elapsed = media.attached_elapsed();
                    let inspector = &mut call.inspector;
                    let _ = media.receive.wire_frame(
                        &wire,
                        elapsed,
                        |track_id, participant_id, samples| {
                            inspector.observe_receive_audio(track_id, participant_id, samples, now);
                        },
                    );
                }
            } else if let Some(media) = call.media.as_mut() {
                let admitted = if wire.kind == MediaPayloadKind::Jpeg {
                    media.receive_video.binary_frame(&wire)
                } else {
                    media
                        .receive_video
                        .tracks()
                        .get(&wire.header.track_id)
                        .is_some_and(|t| t.track.generation() == wire.header.generation)
                };
                if admitted {
                    call.inspector.observe_receive_video_wire(&wire, now);
                }
            }
        }
        Err(err) => {
            bus.emit(json!({
                "type": "session.error",
                "message": format!("invalid binary media frame: {err}"),
            }));
        }
    }
}

fn receive_media_text(
    text: &str,
    call: &mut ActiveSessionCall,
    control: &mut Control,
    audio_io: &mut CallAudioIo,
    bus: &SharedEventBus,
) {
    match parse_call_event_str(text) {
        Ok(Some(event)) => {
            bus.emit_call_event(&event);
            match &event {
                CallEvent::TrackAdded { track, .. } | CallEvent::TrackUpdated { track, .. }
                    if track.direction() == CallTrackDirection::Send =>
                {
                    control.update(&event);
                }
                CallEvent::TrackAdded { call_id: id, track }
                | CallEvent::TrackUpdated { call_id: id, track }
                    if id == &call.call_id =>
                {
                    call.inspector.upsert_receive_track(track);
                    if let Some(media) = call.media.as_mut() {
                        media.receive_video.event(&event, &call.call_id);
                        if let Some(view) =
                            control.call.as_ref().filter(|v| v.call_id == call.call_id)
                        {
                            media.receive_video.roster(view);
                            call.inspector.apply_roster(view);
                        }
                        let _ = media.receive.event(&event, &call.call_id);
                    }
                }
                CallEvent::TrackRemoved {
                    call_id: id,
                    track_id,
                    ..
                } if id == &call.call_id => {
                    call.inspector.mark_receive_track_removed(*track_id);
                    if let Some(media) = call.media.as_mut() {
                        media.receive_video.event(&event, &call.call_id);
                        if media.receive.event(&event, &call.call_id).unwrap_or(false) {
                            let _ = audio_io.clear_playback();
                        }
                    }
                }
                CallEvent::VideoKeyframeRequested { .. } => {
                    if let Some(cap) = call.video_capture.as_mut() {
                        let _ = cap.request_keyframe();
                    }
                }
                CallEvent::Error { code } => {
                    bus.emit(json!({
                        "type": "session.error",
                        "message": format!("media error: {}", serde_json::to_value(code).unwrap_or(Value::Null)),
                    }));
                }
                _ => {}
            }
        }
        Ok(None) => {}
        Err(err) => {
            bus.emit(json!({
                "type": "session.error",
                "message": format!("media text event error: {err}"),
            }));
        }
    }
}

/// Detach a call's media after a send failed.
fn detach_after_send_error(
    call: &mut ActiveSessionCall,
    err: &anyhow::Error,
    bus: &SharedEventBus,
) {
    call.media = None;
    call.video_capture.take();
    call.media_closed_at.get_or_insert_with(Instant::now);
    call.media_closed_err.get_or_insert_with(|| err.to_string());
    bus.emit(json!({
        "type": "media.detached",
        "callId": call.call_id,
        "reason": err.to_string(),
    }));
}

/// Send one audio frame and a camera frame, play due audio and observe decoded video.
async fn on_audio_tick(
    state: &mut SessionState,
    audio_io: &mut CallAudioIo,
    audio_format: AudioFormat,
    bus: &SharedEventBus,
) {
    let Some(call) = state.active_call.as_mut() else {
        return;
    };
    let Some(media) = call.media.as_mut() else {
        return;
    };
    let now = Instant::now();
    if let Ok((samples, finished_once)) = audio_io.next_frame(audio_format, call.muted) {
        if finished_once {
            bus.emit(json!({
                "type": "media.audio_finished",
                "callId": call.call_id,
                "source": audio_io.input_spec().label(),
            }));
        }
        call.inspector.observe_send_audio(&samples, now);
        if let Err(err) = media.send_pcm(&samples, audio_format).await {
            detach_after_send_error(call, &err, bus);
            return;
        }
    }
    if let Some(media) = call.media.as_mut() {
        if let Ok(frames) = media.receive.render_due(media.attached_elapsed()) {
            for mixed in frames {
                call.inspector.observe_receive_mixed_audio(&mixed, now);
                let _ = audio_io.enqueue_playback(&mixed, audio_format.sample_rate());
            }
        }
        let camera_pending = state
            .pending
            .values()
            .any(|p| matches!(p.kind, PendingKind::Camera { .. }));
        if call.camera_enabled && !camera_pending {
            if let Some(frame) = call.video_capture.as_mut().and_then(|c| c.try_recv()) {
                call.inspector
                    .observe_send_video(frame.bytes.len(), frame.flags, now);
                if let Err(err) = media.send_video(&frame).await {
                    detach_after_send_error(call, &err, bus);
                    return;
                }
            }
        }
        let decoded_ids = media.receive_video.poll_decoded_ids();
        for id in decoded_ids {
            if let Some(frame) = media
                .receive_video
                .tracks()
                .get(&id)
                .and_then(|t| t.frame.as_ref())
            {
                call.inspector.observe_receive_video_decoded(id, frame, now);
            }
        }
    }
}

/// Periodic upkeep; returns the stop reason when the session should end.
fn housekeep(
    env: &SessionEnv<'_>,
    control: &Control,
    state: &mut SessionState,
) -> Option<&'static str> {
    let bus = env.bus;
    let now = Instant::now();
    if let Some(p) = env.parent {
        if p.exited() {
            return Some("parent_exited");
        }
    }
    expire_pending_commands(state, now);
    if let Some(call) = state.active_call.as_mut() {
        bus.touch_activity();
        if call
            .hangup_started_at
            .is_some_and(|at| now.saturating_duration_since(at) > COMMAND_TIMEOUT)
            && !call.end_waiters.is_empty()
        {
            for waiter in call.end_waiters.drain(..) {
                let _ = waiter.send(Err(anyhow!(
                    "hangup timed out waiting for terminal call.state"
                )));
            }
        }
        publish_call_media(env, call, now, &mut state.last_stats_emitted);
        if now.saturating_duration_since(state.last_wav_flush) >= Duration::from_secs(1) {
            state.last_wav_flush = now;
            call.inspector.flush_recording();
        }
        if call
            .media_closed_at
            .is_some_and(|at| now.saturating_duration_since(at) >= MEDIA_CLOSED_END_GRACE)
        {
            let err = call
                .media_closed_err
                .clone()
                .unwrap_or_else(|| "call media socket closed".into());
            bus.emit(json!({
                "type": "session.error",
                "message": err,
            }));
            call.media_closed_at = None;
            call.media_attach_failed = true;
        }
    } else {
        let keep_alive = control.offer.is_some()
            || control.pending_offer.is_some()
            || !state.pending.is_empty()
            || state.waiting_offer.is_some()
            || !state.rec_jobs.is_empty()
            || bus.has_active_waiters();
        if keep_alive {
            bus.touch_activity();
        } else if env.options.idle_timeout > 0
            && bus.idle_for(now) >= Duration::from_secs(env.options.idle_timeout)
        {
            return Some("idle_timeout");
        }
    }
    None
}

/// Expire timed-out pending control commands.
fn expire_pending_commands(state: &mut SessionState, now: Instant) {
    let expired: Vec<String> = state
        .pending
        .iter()
        .filter(|(_, p)| now.saturating_duration_since(p.sent_at) > COMMAND_TIMEOUT)
        .map(|(k, _)| k.clone())
        .collect();
    for key in expired {
        if let Some(mut req) = state.pending.remove(&key) {
            if matches!(req.kind, PendingKind::Hangup) {
                if let Some(call) = state.active_call.as_mut() {
                    for waiter in call.end_waiters.drain(..) {
                        let _ = waiter.send(Err(anyhow!(
                            "hangup timed out waiting for daemon confirmation"
                        )));
                    }
                }
            } else if matches!(
                req.kind,
                PendingKind::Ready {
                    for_waiting_offer: true,
                    ..
                }
            ) {
                if let Some(staged) = state.waiting_offer.take() {
                    let _ = staged.reply.send(Err(anyhow!(
                        "call readiness timed out while preparing incoming offer"
                    )));
                }
            } else if matches!(req.kind, PendingKind::Ready { initial: true, .. }) {
                state
                    .startup_ready_error
                    .get_or_insert_with(|| "initial call.ready timed out".into());
            }
            if let Some(reply) = req.reply.take() {
                let _ = reply.send(Err(anyhow!(
                    "call command timed out; check session status before retrying"
                )));
            }
        }
    }
}

/// Update live media watch for concurrent `wait` requests and emit the periodic
/// stats and snapshots.
fn publish_call_media(
    env: &SessionEnv<'_>,
    call: &mut ActiveSessionCall,
    now: Instant,
    last_stats_emitted: &mut Instant,
) {
    let bus = env.bus;
    let options = env.options;
    let report = call.inspector.report(now);
    bus.publish_media(Some((call.call_id.clone(), report.clone())));
    if options.stats_interval > 0
        && call.media.is_some()
        && now.saturating_duration_since(*last_stats_emitted)
            >= Duration::from_millis(options.stats_interval)
    {
        *last_stats_emitted = now;
        bus.emit(json!({
            "type": "media.stats",
            "callId": call.call_id,
            "media": report,
        }));
    }
    if options.snapshot_interval > 0
        && call.media.is_some()
        && now.saturating_duration_since(call.last_snapshot_at)
            >= Duration::from_millis(options.snapshot_interval)
    {
        call.last_snapshot_at = now;
        let snap_dir = env.session_dir.join("snapshots");
        if let Ok(snaps) = call.inspector.save_snapshots(None, &snap_dir, false) {
            for snap in snaps {
                bus.emit(json!({
                    "type": "media.snapshot",
                    "callId": call.call_id,
                    "snapshot": snap,
                }));
            }
        }
    }
}
