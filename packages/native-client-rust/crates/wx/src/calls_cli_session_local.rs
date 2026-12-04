//! Local session commands: the IPC request each forwarding command sends, and
//! the steps `start_detached` takes to launch a background session.
use super::*;

/// The request, target and reply wait of a command that forwards one call
/// operation to a running session.
pub(super) fn forwarded_request(command: SessionCommand) -> (SessionTargetArgs, Value, Duration) {
    match command {
        SessionCommand::Status { target } => {
            (target, json!({ "op": "status" }), Duration::from_secs(15))
        }
        SessionCommand::Ready { target, state } => (
            target,
            json!({ "op": "ready", "ready": state == "on" }),
            Duration::from_secs(35),
        ),
        SessionCommand::Dial {
            target,
            contact,
            video,
            muted,
            camera_off,
            audio,
            video_source,
        } => (
            target,
            json!({
                "op": "dial",
                "contact": contact,
                "video": video,
                "muted": muted,
                "cameraOff": camera_off,
                "audio": audio.map(resolve_audio_spec_path),
                "videoSource": video_source.map(resolve_video_spec_path),
            }),
            Duration::from_secs(40),
        ),
        SessionCommand::Answer {
            target,
            call_id,
            muted,
            camera_off,
            audio,
            video_source,
        } => (
            target,
            json!({
                "op": "answer",
                "callId": call_id,
                "muted": muted,
                "cameraOff": camera_off,
                "audio": audio.map(resolve_audio_spec_path),
                "videoSource": video_source.map(resolve_video_spec_path),
            }),
            Duration::from_secs(40),
        ),
        SessionCommand::Reject { target, call_id } => (
            target,
            json!({ "op": "reject", "callId": call_id }),
            Duration::from_secs(35),
        ),
        SessionCommand::Hangup { target } => {
            (target, json!({ "op": "hangup" }), Duration::from_secs(45))
        }
        SessionCommand::Conference { command: Some(cmd) } => match cmd {
            SessionConferenceCommand::Start {
                target,
                group,
                invitees,
                video,
                muted,
                camera_off,
                audio,
                video_source,
            } => (
                target,
                json!({
                    "op": "conference.start",
                    "group": group,
                    "invitees": invitees,
                    "video": video,
                    "muted": muted,
                    "cameraOff": camera_off,
                    "audio": audio.map(resolve_audio_spec_path),
                    "videoSource": video_source.map(resolve_video_spec_path),
                }),
                Duration::from_secs(40),
            ),
            SessionConferenceCommand::Join {
                target,
                group,
                invitation_id,
                video,
                muted,
                camera_off,
                audio,
                video_source,
            } => (
                target,
                json!({
                    "op": "conference.join",
                    "group": group,
                    "invitationId": invitation_id,
                    "video": video,
                    "muted": muted,
                    "cameraOff": camera_off,
                    "audio": audio.map(resolve_audio_spec_path),
                    "videoSource": video_source.map(resolve_video_spec_path),
                }),
                Duration::from_secs(40),
            ),
            SessionConferenceCommand::Invite { target, contacts } => (
                target,
                json!({ "op": "conference.invite", "contacts": contacts }),
                Duration::from_secs(35),
            ),
        },
        other => forwarded_media_request(other),
    }
}

/// [`forwarded_request`] for the media, device and recording operations.
fn forwarded_media_request(command: SessionCommand) -> (SessionTargetArgs, Value, Duration) {
    match command {
        SessionCommand::Mute { target } => (
            target,
            json!({ "op": "mute", "muted": true }),
            Duration::from_secs(35),
        ),
        SessionCommand::Unmute { target } => (
            target,
            json!({ "op": "mute", "muted": false }),
            Duration::from_secs(35),
        ),
        SessionCommand::Camera { target, state } => (
            target,
            json!({ "op": "camera", "enabled": state == "on" }),
            Duration::from_secs(35),
        ),
        SessionCommand::Watch {
            target,
            state,
            track,
        } => (
            target,
            json!({ "op": "watch", "enabled": state == "on", "track": track }),
            Duration::from_secs(35),
        ),
        SessionCommand::ClearAudio { target } => (
            target,
            json!({ "op": "clear_audio" }),
            Duration::from_secs(35),
        ),
        SessionCommand::ClearVideo { target } => (
            target,
            json!({ "op": "clear_video" }),
            Duration::from_secs(35),
        ),
        SessionCommand::Audio { target, source } => (
            target,
            json!({ "op": "audio", "source": resolve_audio_spec_path(source) }),
            Duration::from_secs(20),
        ),
        SessionCommand::Video { target, source } => (
            target,
            json!({ "op": "video", "source": resolve_video_spec_path(source) }),
            Duration::from_secs(20),
        ),
        SessionCommand::Keyframe { target, track } => (
            target,
            json!({ "op": "keyframe", "track": track }),
            Duration::from_secs(15),
        ),
        SessionCommand::Snapshot { target, track, out } => (
            target,
            json!({
                "op": "snapshot",
                "track": track,
                "out": out.map(|p| resolve_client_path(p).display().to_string()),
            }),
            Duration::from_secs(15),
        ),
        SessionCommand::Record { command: Some(cmd) } => match cmd {
            SessionRecordCommand::Start { target, out } => (
                target,
                json!({
                    "op": "record.start",
                    "dir": out.map(|p| resolve_client_path(p).display().to_string()),
                }),
                Duration::from_secs(15),
            ),
            SessionRecordCommand::Stop { target } => (
                target,
                json!({ "op": "record.stop" }),
                Duration::from_secs(60),
            ),
        },
        SessionCommand::Start { .. }
        | SessionCommand::Run { .. }
        | SessionCommand::List { .. }
        | SessionCommand::Stop { .. }
        | SessionCommand::Events { .. }
        | SessionCommand::Wait(_)
        | SessionCommand::Status { .. }
        | SessionCommand::Ready { .. }
        | SessionCommand::Dial { .. }
        | SessionCommand::Answer { .. }
        | SessionCommand::Reject { .. }
        | SessionCommand::Hangup { .. }
        | SessionCommand::Conference { .. }
        | SessionCommand::Record { command: None } => {
            unreachable!("run_local and forwarded_request handle these session commands")
        }
    }
}

/// Serialize concurrent `session start` invocations for the same directory.
pub(super) fn lock_session_start(name: &str, session_dir: &Path) -> Result<File> {
    let start_lock = wechat_platform::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(session_dir.join("start.lock"))?;
    ensure!(
        start_lock.metadata()?.is_file() && wechat_platform::private_file(&start_lock)?,
        "session start lock must be a private owned regular file"
    );
    start_lock.try_lock_exclusive().with_context(|| {
        format!("another `wx calls session start` is already starting {name:?}")
    })?;
    Ok(start_lock)
}

pub(super) fn open_session_log(log_path: &Path) -> Result<File> {
    let log_file = wechat_platform::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(log_path)?;
    ensure!(
        log_file.metadata()?.is_file() && wechat_platform::private_file(&log_file)?,
        "session log must be a private owned regular file"
    );
    Ok(log_file)
}

/// The detached `wx calls session run` command line, without its standard streams.
pub(super) fn session_run_command(
    spawn: &SessionSpawnContext,
    options: &SessionRunOptions,
    session_dir: &Path,
    token_file: &Path,
    executable: &Path,
) -> ProcessCommand {
    let mut cmd = ProcessCommand::new(executable);
    cmd.env_remove("AGENT_WECHAT_TOKEN");
    cmd.arg("--server")
        .arg(&spawn.endpoint)
        .arg("--token-file")
        .arg(token_file)
        .arg("--account")
        .arg(&spawn.account);
    if let Some(ca) = &spawn.ca_cert_file {
        cmd.arg("--ca-cert-file")
            .arg(resolve_client_path(ca.clone()));
    }
    cmd.args(["calls", "session", "run"])
        .arg("--name")
        .arg(&options.name)
        .arg("--dir")
        .arg(session_dir)
        .arg("--audio")
        .arg(&options.audio)
        .arg("--output")
        .arg(&options.output)
        .arg("--video")
        .arg(&options.video)
        .arg("--receive-video-codec")
        .arg(&options.receive_video_codec)
        .arg("--snapshot-interval")
        .arg(options.snapshot_interval.to_string())
        .arg("--stats-interval")
        .arg(options.stats_interval.to_string())
        .arg("--idle-timeout")
        .arg(options.idle_timeout.to_string());
    if options.ready {
        cmd.arg("--ready");
    }
    if let Some(rec) = &options.record_dir {
        cmd.arg("--record-dir").arg(rec);
    }
    cmd
}

/// Poll the started session until it answers `status` (and is ready when
/// `wait_for_ready`), exits, or the start-up deadline passes.
pub(super) async fn wait_for_session_startup(
    child: &mut std::process::Child,
    log_path: &Path,
    session_dir: &Path,
    wait_for_ready: bool,
    deadline: Instant,
) -> Result<Value> {
    loop {
        if let Some(status) = child.try_wait()? {
            let tail = read_private_tail(log_path, 8);
            bail!(
                "call session exited before becoming ready ({status}){}",
                if tail.is_empty() {
                    String::new()
                } else {
                    format!(":\n{tail}")
                }
            );
        }
        if Instant::now() >= deadline {
            bail!("call session readiness deadline reached");
        }
        if let Ok(Some(meta)) = read_metadata(session_dir) {
            if meta.pid == child.id() {
                if let Ok(status) = ipc_call_dir(
                    session_dir,
                    json!({ "op": "status" }),
                    Duration::from_millis(800),
                )
                .await
                {
                    if let Some(err) = status
                        .pointer("/session/readyError")
                        .and_then(Value::as_str)
                    {
                        bail!("call session readiness rejected: {err}");
                    }
                    if !wait_for_ready
                        || status.pointer("/session/ready").and_then(Value::as_bool) == Some(true)
                    {
                        return Ok(status);
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
}

/// Stop a session process that failed to start: ask it to terminate, wait
/// briefly, then kill it.
pub(super) async fn stop_failed_session(child: &mut std::process::Child) -> Result<()> {
    if child.try_wait()?.is_none() {
        #[cfg(unix)]
        unsafe {
            libc::kill(child.id() as i32, libc::SIGTERM);
        }
        #[cfg(windows)]
        {
            let _ = child.kill();
        }
        for _ in 0..30 {
            if child.try_wait()?.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(())
}
