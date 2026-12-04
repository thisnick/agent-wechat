//! The steps of the foreground session actor that `run_foreground` in
//! `calls_cli_session.rs` runs: start-up, one `select!` loop whose branches
//! call the handlers here, and teardown.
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

/// The local IPC listener, when one runs.
#[derive(Default)]
pub(super) struct SessionIpc {
    pub(super) secret: Option<String>,
    pub(super) socket_path: Option<PathBuf>,
    pub(super) port: Option<u16>,
    pub(super) task: Option<tokio::task::JoinHandle<()>>,
}

/// Connect to the daemon's calls socket and check the negotiated audio format.
pub(super) async fn connect_control(
    remote: &Remote,
    session_dir: &Path,
) -> Result<(Control, CallEvent, AudioFormat)> {
    let (mut control, hello) = Control::connect(remote).await?;
    // Remove any ephemeral bearer token file written by `start_detached` now that we connected.
    let _ = fs::remove_file(session_dir.join("auth.token"));
    if control.format != CallAudioFormat::default() {
        control.close().await;
        bail!("unsupported negotiated call audio format");
    }
    let audio_format = AudioFormat::new(
        control.format.sample_rate,
        control.format.channels,
        control.format.frame_ms,
    )?;
    Ok((control, hello, audio_format))
}

pub(super) fn lock_session_dir(name: &str, session_dir: &Path) -> Result<File> {
    let lock_file = wechat_platform::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(session_dir.join("session.lock"))?;
    if lock_file.try_lock_exclusive().is_err() {
        bail!(
            "call session {:?} already holds lock in {}",
            name,
            session_dir.display()
        );
    }
    Ok(lock_file)
}

pub(super) fn start_stdio_writer(
    stdio: bool,
) -> (Option<Arc<StdioQueue>>, Option<tokio::task::JoinHandle<()>>) {
    if stdio {
        let queue = StdioQueue::new(STDIO_QUEUE_CAP);
        let queue_r = queue.clone();
        let writer = tokio::spawn(async move {
            let mut out = tokio::io::stdout();
            while let Some(line) = queue_r.pop_wait().await {
                if out.write_all(line.as_bytes()).await.is_err()
                    || out.write_all(b"\n").await.is_err()
                    || out.flush().await.is_err()
                {
                    break;
                }
            }
        });
        (Some(queue), Some(writer))
    } else {
        (None, None)
    }
}

pub(super) async fn start_ipc_listener(
    session_dir: &Path,
    bus: &Arc<SharedEventBus>,
    cmd_tx: &mpsc::Sender<EngineCommand>,
    shutdown_rx: &watch::Receiver<bool>,
) -> Result<SessionIpc> {
    let mut ipc = SessionIpc::default();
    let ipc_permits = Arc::new(Semaphore::new(64));
    #[cfg(unix)]
    {
        let sock_path = allocate_ipc_socket_path(session_dir)?;
        let _ = fs::remove_file(&sock_path);
        let listener = tokio::net::UnixListener::bind(&sock_path).with_context(|| {
            format!("failed to bind session IPC socket {}", sock_path.display())
        })?;
        wechat_platform::protect_path(&sock_path, false)?;
        ipc.socket_path = Some(sock_path);
        let bus_c = bus.clone();
        let cmd_tx_c = cmd_tx.clone();
        let mut stop_c = shutdown_rx.clone();
        ipc.task = Some(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_c.changed() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { continue; };
                        let Ok(permit) = ipc_permits.clone().try_acquire_owned() else {
                            drop(stream);
                            continue;
                        };
                        let bus_h = bus_c.clone();
                        let cmd_h = cmd_tx_c.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let (r, w) = stream.into_split();
                            handle_ipc_stream(r, w, bus_h, cmd_h, None).await;
                        });
                    }
                }
            }
        }));
    }
    #[cfg(windows)]
    {
        let _ = session_dir;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let secret = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        ipc.port = Some(port);
        ipc.secret = Some(secret.clone());
        let bus_c = bus.clone();
        let cmd_tx_c = cmd_tx.clone();
        let mut stop_c = shutdown_rx.clone();
        ipc.task = Some(tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_c.changed() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { continue; };
                        let Ok(permit) = ipc_permits.clone().try_acquire_owned() else {
                            drop(stream);
                            continue;
                        };
                        let bus_h = bus_c.clone();
                        let cmd_h = cmd_tx_c.clone();
                        let sec = Some(secret.clone());
                        tokio::spawn(async move {
                            let _permit = permit;
                            let (r, w) = stream.into_split();
                            handle_ipc_stream(r, w, bus_h, cmd_h, sec).await;
                        });
                    }
                }
            }
        }));
    }
    Ok(ipc)
}

/// Write `session.json` for `list`, `stop` and the IPC clients; returns this
/// process ID.
pub(super) fn write_session_metadata(
    name: &str,
    session_dir: &Path,
    account: &str,
    endpoint: &str,
    ipc: &mut SessionIpc,
) -> Result<u32> {
    let pid = std::process::id();
    let (start_ticks, executable) = wechat_platform::process_identity(pid)
        .map(|(t, e)| (Some(t), Some(e)))
        .unwrap_or((None, None));
    let metadata = SessionMetadata {
        name: name.to_owned(),
        pid,
        start_ticks,
        executable,
        account: account.to_owned(),
        endpoint: endpoint.to_owned(),
        started_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        ipc_socket: ipc.socket_path.clone(),
        ipc_port: ipc.port,
        ipc_secret: ipc.secret.take(),
    };
    write_private_file(
        &session_dir.join("session.json"),
        &serde_json::to_vec_pretty(&metadata)?,
    )?;
    Ok(pid)
}

/// Read NDJSON commands from stdin for `--stdio` and write each reply.
pub(super) async fn stdio_reader(
    cmd_tx_c: mpsc::Sender<EngineCommand>,
    bus_c: Arc<SharedEventBus>,
    out_queue: Arc<StdioQueue>,
    shutdown_c: watch::Sender<bool>,
) {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        bus_c.touch_activity();
        let parsed: Result<Value, _> = serde_json::from_str(trimmed);
        let mut stop_flushed_tx: Option<oneshot::Sender<()>> = None;
        let reply_json = match parsed {
            Ok(req) => {
                let req_id = req.get("id").cloned();
                let op = req.get("op").and_then(Value::as_str).unwrap_or("");
                let res = if op == "wait" {
                    run_wait_request(&bus_c, &req).await
                } else if op == "events" {
                    let after = req.get("after").and_then(Value::as_u64).unwrap_or(0);
                    let limit = req
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(200)
                        .min(4096) as usize;
                    Ok(json!({
                        "eventSeq": bus_c.current_seq(),
                        "events": bus_c.events_after(after, limit),
                    }))
                } else {
                    let (tx, rx) = oneshot::channel();
                    let flushed = if op == "stop" {
                        let (ftx, frx) = oneshot::channel();
                        stop_flushed_tx = Some(ftx);
                        Some(frx)
                    } else {
                        None
                    };
                    if cmd_tx_c
                        .send(EngineCommand {
                            request: req,
                            reply: tx,
                            flushed,
                        })
                        .await
                        .is_err()
                    {
                        Err(anyhow!("session stopped"))
                    } else {
                        match timeout(Duration::from_secs(65), rx).await {
                            Ok(Ok(res)) => res,
                            Ok(Err(_)) => Err(anyhow!("session stopped")),
                            Err(_) => Err(anyhow!("command timed out waiting for session reply")),
                        }
                    }
                };
                match res {
                    Ok(val) => ipc_ok(req_id.as_ref(), val),
                    Err(err) => {
                        let (_, code) = crate::outcome::classify(&err);
                        ipc_err(req_id.as_ref(), &code, err.to_string())
                    }
                }
            }
            Err(err) => ipc_err(None, "invalid_arguments", format!("invalid JSON: {err}")),
        };
        let line = serde_json::to_string(&reply_json).unwrap_or_default();
        out_queue.push(line, StdioPriority::Reply);
        if let Some(ftx) = stop_flushed_tx {
            let _ = ftx.send(());
            return;
        }
    }
    // Stdin closed -> initiate clean shutdown.
    let _ = shutdown_c.send(true);
}

pub(super) async fn advertise_initial_ready(
    control: &mut Control,
    bus: &SharedEventBus,
    receive_codec: CallVideoCodec,
    pending: &mut HashMap<String, PendingRequest>,
) -> Result<()> {
    let daemon_video = control.capabilities.direct_video || control.capabilities.conference_video;
    let video_caps = tokio::task::spawn_blocking(move || {
        client_video_capabilities_with_receive(daemon_video, None, Some(vec![receive_codec]))
    })
    .await
    .context("video capability probe failed")?;
    let rid = request_id();
    let before = bus.current_seq();
    let format = control.format;
    send_json(
        &mut control.socket,
        &CallCommand::Ready {
            request_id: rid.clone(),
            ready: true,
            format,
            scope: Some(CallReadyScope::All),
            video: video_caps,
        },
    )
    .await?;
    pending.insert(
        rid,
        PendingRequest {
            kind: PendingKind::Ready {
                scope: Some(CallReadyScope::All),
                initial: true,
                for_waiting_offer: false,
                followup: None,
            },
            event_seq_before: before,
            reply: None,
            sent_at: Instant::now(),
        },
    );
    Ok(())
}

/// Run the session until a stop request, signal, idle timeout or control
/// socket failure, which is the inner result. The caller returns an outer
/// error at once, without its teardown; only resolving the media endpoint
/// fails that way.
pub(super) async fn run_session_loop(
    env: &SessionEnv<'_>,
    control: &mut Control,
    audio_io: &mut CallAudioIo,
    state: &mut SessionState,
    wakeups: &mut SessionWakeups,
    stop: &mut SessionStop,
) -> Result<Result<()>> {
    let bus = env.bus;
    let loop_result = loop {
        attach_connected_media(env, control, audio_io, state).await?;
        sync_media_tracks(control, audio_io, state);
        promote_waiting_offer(control, state).await;

        #[cfg(unix)]
        let term_fut = wakeups.sigterm.recv();
        #[cfg(windows)]
        let term_fut = std::future::pending::<Option<()>>();

        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                stop.reason = Some("sigint".into());
                break Ok(());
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

/// Hang up the active owned call if requested and hand its end waiters to its recording.
pub(super) async fn end_active_call(
    control: &mut Control,
    state: &mut SessionState,
    stop_hangup: bool,
    bus: &SharedEventBus,
) {
    let Some(mut call) = state.active_call.take() else {
        return;
    };
    call.video_capture.take();
    if stop_hangup {
        let _ = super::super::audio::terminate_owned(control, &call.call_id).await;
    }
    drop(call.media);
    let end_waiters: Vec<(bool, oneshot::Sender<Result<Value>>)> =
        call.end_waiters.drain(..).map(|w| (true, w)).collect();
    if let Some(rec) = call.inspector.take_recorder() {
        state
            .rec_jobs
            .spawn(call.call_id.clone(), rec, Vec::new(), end_waiters);
    } else if let Some(job) = state.rec_jobs.latest_for_call_mut(&call.call_id) {
        job.end_waiters.extend(end_waiters);
    } else {
        let seq = bus.current_seq();
        for (ended, waiter) in end_waiters {
            let _ = waiter.send(Ok(json!({
                "callId": call.call_id,
                "hadCall": true,
                "ended": ended,
                "eventSeq": seq,
                "recording": state.last_recording,
            })));
        }
    }
}

/// Wait, within the shutdown limit, for background recordings to finish.
pub(super) async fn drain_recordings(
    state: &mut SessionState,
    rec_done_rx: &mut mpsc::UnboundedReceiver<FinishedRecording>,
    bus: &Arc<SharedEventBus>,
) {
    let drain_deadline = tokio::time::Instant::now() + SHUTDOWN_RECORDING_DRAIN_TIMEOUT;
    while !state.rec_jobs.is_empty() {
        let now = tokio::time::Instant::now();
        if now >= drain_deadline {
            state.rec_jobs.fail_remaining(
                bus,
                "timed out waiting for recording finish during shutdown",
            );
            break;
        }
        match timeout(drain_deadline - now, rec_done_rx.recv()).await {
            Ok(Some(finished)) => {
                state.rec_jobs.complete(
                    finished,
                    &mut state.active_call,
                    bus,
                    &mut state.last_recording,
                );
            }
            _ => {
                state
                    .rec_jobs
                    .fail_remaining(bus, "recording worker stopped during shutdown");
                break;
            }
        }
    }
}
