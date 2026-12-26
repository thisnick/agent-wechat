//! The steps `run_foreground` in `calls_cli_session.rs` runs before and after
//! the session loop: start-up (control socket, session lock, stdio and IPC,
//! session metadata, initial readiness) and teardown (ending the active call,
//! draining recordings).
use super::session_loop::SessionState;
use super::*;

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

#[cfg(unix)]
fn allocate_ipc_socket_path(session_dir: &Path) -> Result<PathBuf> {
    let direct = session_dir.join("s.sock");
    // macOS sockaddr_un.sun_path is 104 bytes (103 chars + NUL); keep margin for safety.
    if direct.as_os_str().len() <= 96 {
        return Ok(direct);
    }
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(session_dir.as_os_str().as_encoded_bytes());
    let hex: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
    let base = std::env::temp_dir().join(format!("wx-{}", wechat_platform::user_key()));
    ensure_private_dir_exact(&base)?;
    Ok(base.join(format!("{hex}.sock")))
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
    let host_video = control.video_capabilities.clone();
    let video_caps = tokio::task::spawn_blocking(move || {
        client_video_capabilities_with_receive(daemon_video, None, Some(vec![receive_codec]))
            .map(|caps| adopt_host_video_limits(caps, host_video.as_ref()))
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
    // `terminate_owned` succeeds once the call is ended or the service is no
    // longer busy, which can come before the call's own `ended` state.
    let terminated = stop_hangup
        && super::super::audio::terminate_owned(control, &call.call_id)
            .await
            .is_ok();
    drop(call.media);
    let call_state = control
        .call
        .as_ref()
        .filter(|view| view.call_id == call.call_id)
        .map(|view| view.state);
    let end = CallEnd::at_session_stop(terminated, call_state, control.availability.busy);
    let end_waiters: Vec<EndWaiter> = call.end_waiters.drain(..).map(|w| (end, w)).collect();
    if let Some(rec) = call.inspector.take_recorder() {
        state
            .rec_jobs
            .spawn(call.call_id.clone(), rec, Vec::new(), end_waiters);
    } else if let Some(job) = state.rec_jobs.latest_for_call_mut(&call.call_id) {
        job.end_waiters.extend(end_waiters);
    } else {
        let seq = bus.current_seq();
        for (end, waiter) in end_waiters {
            let reply = end.reply(&call.call_id, seq, state.last_recording.as_ref());
            let _ = waiter.send(Ok(reply));
        }
    }
}

/// What a `hangup` waiting for the owned call is told when the session lets
/// the call go.
#[derive(Clone, Copy, Debug)]
pub(super) struct CallEnd {
    /// Whether the call ended.
    pub(super) ended: bool,
    /// The call's state then, when known. `uncertain` means the service has
    /// not confirmed the end yet, as after cancelling a call still being set up.
    pub(super) state: Option<CallState>,
}

/// A `hangup` waiting for the owned call to end, and what it will be told.
pub(super) type EndWaiter = (CallEnd, oneshot::Sender<Result<Value>>);

impl CallEnd {
    /// The end of a call that reached `state`.
    pub(super) fn at(state: CallState) -> Self {
        Self {
            ended: state == CallState::Ended,
            state: Some(state),
        }
    }

    /// The end reported when the session stops with the call still active.
    /// The call ended if termination succeeded, its stored state is `ended`,
    /// or the service is no longer busy. The stored view can lag behind the
    /// service, so an ended call is reported as `ended`, never beside an
    /// older state such as `connected`.
    pub(super) fn at_session_stop(terminated: bool, state: Option<CallState>, busy: bool) -> Self {
        if terminated || state == Some(CallState::Ended) || !busy {
            Self::at(CallState::Ended)
        } else {
            Self {
                ended: false,
                state,
            }
        }
    }

    /// The `hangup` reply. `state` sits beside `ended`, so a call whose end is
    /// not confirmed yet reads `Ended: No` with `State: uncertain`.
    pub(super) fn reply(
        self,
        call_id: &str,
        event_seq: u64,
        recording: Option<&RecordingReport>,
    ) -> Value {
        json!({
            "callId": call_id,
            "hadCall": true,
            "ended": self.ended,
            "state": self.state,
            "eventSeq": event_seq,
            "recording": recording,
        })
    }
}

/// Wait, within the shutdown limit, for background recordings to finish.
pub(super) async fn drain_recordings(
    state: &mut SessionState,
    rec_done_rx: &mut mpsc::UnboundedReceiver<FinishedRecording>,
    bus: &Arc<SharedEventBus>,
) {
    let drain_deadline = tokio::time::Instant::now() + SHUTDOWN_RECORDING_DRAIN_TIMEOUT;
    if !state.rec_jobs.is_empty() {
        state.rec_jobs.begin_shutdown(ShutdownBudget::from_total(
            Instant::now(),
            SHUTDOWN_RECORDING_FINISH_BUDGET,
            SHUTDOWN_RECORDING_COPY_RESERVE,
        ));
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hangup_reply_shows_an_unconfirmed_end_as_uncertain() {
        let reply = CallEnd::at(CallState::Uncertain).reply("call-1", 7, None);
        assert_eq!(reply["ended"], false);
        assert_eq!(reply["state"], "uncertain");
        let text = crate::output::details(&reply);
        assert!(text.contains("Ended: No\n"), "{text}");
        assert!(text.contains("State: uncertain\n"), "{text}");

        let ended = CallEnd::at(CallState::Ended).reply("call-1", 9, None);
        assert_eq!(ended["ended"], true);
        assert_eq!(ended["state"], "ended");
        for field in ["callId", "hadCall", "eventSeq", "recording"] {
            assert!(ended.get(field).is_some(), "{field} stays in the reply");
        }
    }

    #[test]
    fn a_session_stop_reports_an_ended_call_with_the_ended_state() {
        let stop = |terminated, state, busy| {
            let end = CallEnd::at_session_stop(terminated, state, busy);
            (end.ended, end.state)
        };
        let ended = (true, Some(CallState::Ended));
        // Termination succeeded, or the service is no longer busy, before the
        // stored view caught up: still reported as ended.
        assert_eq!(stop(true, Some(CallState::Connected), true), ended);
        assert_eq!(stop(false, Some(CallState::Ending), false), ended);
        assert_eq!(stop(false, Some(CallState::Ended), true), ended);
        // Not ended: the stored state is reported as it is.
        assert_eq!(
            stop(false, Some(CallState::Uncertain), true),
            (false, Some(CallState::Uncertain))
        );
        assert_eq!(
            stop(false, Some(CallState::Connected), true),
            (false, Some(CallState::Connected))
        );
        assert_eq!(stop(false, None, true), (false, None));
    }
}
