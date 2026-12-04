//! The steps of an interactive owned call (`owned_call` in `calls_cli_audio.rs`):
//! roster and attach upkeep, then one handler per `select!` branch.
use super::super::{interaction, levels::CallLevels, video::LocalVideoCapture};
use super::*;
use std::collections::BTreeMap;

/// What every step of an interactive call reads and never changes.
pub(super) struct CallEnv<'a> {
    pub(super) remote: &'a Remote,
    pub(super) call_id: &'a str,
    pub(super) owner_token: &'a str,
    pub(super) intent: &'a ActiveCallIntent,
    pub(super) format: AudioFormat,
    pub(super) cancellation: &'a Cancellation,
}

/// What an interactive call keeps between loop iterations. Fields drop in
/// declaration order, so they are listed in the reverse of their creation order
/// to drop as the locals they replaced did.
pub(super) struct CallUi {
    pub(super) levels: CallLevels,
    pub(super) device_change: DeviceChange,
    pub(super) interaction: interaction::Interaction,
    pub(super) pending: BTreeMap<String, (Instant, PendingKind)>,
    pub(super) media_closed_err: Option<anyhow::Error>,
    pub(super) media_closed_at: Option<Instant>,
    pub(super) video_capture: Option<LocalVideoCapture>,
    pub(super) speaker_enabled: bool,
    pub(super) camera_enabled: bool,
    pub(super) muted: bool,
}

/// Follow the call's roster; `Some(true)` once it ended.
pub(super) fn apply_call_view(
    control: &Control,
    call_id: &str,
    media: &mut Option<MediaClient>,
    levels: &mut CallLevels,
) -> Result<Option<bool>> {
    if let Some(view) = control.call.as_ref().filter(|view| view.call_id == call_id) {
        levels.roster(view);
        if let Some(media) = media {
            media.receive.roster(view)?;
            media.receive_video.roster(view);
        }
        match view.state {
            CallState::Ended => return Ok(Some(true)),
            CallState::Uncertain => {
                bail!("call outcome unknown; check calls status before retrying")
            }
            _ => {}
        }
    }
    Ok(None)
}

pub(super) fn report_invitation_results(
    control: &mut Control,
    call_id: &str,
    levels: &mut CallLevels,
) {
    while let Some((id, results)) = control.invitation_results.pop_front() {
        if id == call_id {
            for result in results {
                let state = match result.status {
                    wechat_core::call_types::CallInvitationStatus::Submitted => {
                        "submitted; waiting for acceptance"
                    }
                    wechat_core::call_types::CallInvitationStatus::Rejected => "rejected",
                    wechat_core::call_types::CallInvitationStatus::Unknown => "unknown",
                    wechat_core::call_types::CallInvitationStatus::Uncertain => {
                        "outcome uncertain; do not resend"
                    }
                };
                levels.notice(&format!(
                    "Invitation to {}: {state}{}",
                    super::super::levels::clean_label(&result.contact_id, 64),
                    if result.verification_required {
                        "; contact verification required"
                    } else {
                        ""
                    }
                ));
            }
        }
    }
}

pub(super) fn sync_call_media(
    control: &Control,
    call_id: &str,
    media: &mut Option<MediaClient>,
    audio: &mut LocalAudio,
    ui: &mut CallUi,
) -> Result<()> {
    if let Some(media) = media {
        let (audio_changed, video_changed) = media.synchronize_tracks(control, call_id)?;
        if audio_changed {
            audio.discard_capture();
            ui.levels.clear_microphone();
        }
        if video_changed && ui.camera_enabled {
            if let Some(capture) = ui.video_capture.as_mut() {
                let _ = capture.request_keyframe();
            }
        }
    }
    Ok(())
}

/// Attach media once the call connects; `Some(false)` when cancelled meanwhile.
pub(super) async fn attach_call_media(
    env: &CallEnv<'_>,
    control: &mut Control,
    media: &mut Option<MediaClient>,
    audio: &mut LocalAudio,
    ui: &mut CallUi,
) -> Result<Option<bool>> {
    let mut attached = tokio::select! {
        _=env.cancellation.wait()=>return Ok(Some(false)),
        result=attach_media(env.remote,control,env.call_id,env.owner_token)=>result?,
    };
    attached
        .receive_video
        .set_peer_label(&env.intent.peer_label);
    if let Some(view) = control
        .call
        .as_ref()
        .filter(|view| view.call_id == env.call_id)
    {
        attached.receive.roster(view)?;
        attached.receive_video.roster(view);
    }
    let audio_sources = attached.receive.track_count();
    let video_sources = attached.receive_video.active_track_count();
    audio.discard_capture();
    ui.levels.clear_microphone();
    *media = Some(attached);
    let failed_start = ensure_video_capture(
        &mut ui.video_capture,
        &mut ui.camera_enabled,
        &env.intent.camera_source,
        media.as_ref(),
        &mut ui.levels,
    )
    .await;
    if failed_start {
        let id = request_id();
        let _ = send_json(
            &mut control.socket,
            &CallCommand::Camera {
                request_id: id,
                call_id: env.call_id.into(),
                enabled: false,
            },
        )
        .await;
    }
    if video_sources > 0 || env.intent.video_allowed {
        ui.levels.notice(&format!(
            "Connected. Audio tracks: {audio_sources}, video tracks: {video_sources}."
        ));
    } else {
        ui.levels.notice(&format!(
            "Connected. Microphone and speakers active; {audio_sources} receive tracks."
        ));
    }
    Ok(None)
}

/// One line of keyboard input; `Some(false)` when the user leaves.
pub(super) async fn on_call_line(
    env: &CallEnv<'_>,
    control: &mut Control,
    media: Option<&MediaClient>,
    audio: &mut LocalAudio,
    ui: &mut CallUi,
    line: &str,
) -> Result<Option<bool>> {
    ui.levels.input_received();
    let trimmed = line.trim();
    match trimmed {
        "l" | "leave" | "h" | "hangup" | "q" => return Ok(Some(false)),
        "m" | "mute" => toggle_microphone(env, control, audio, ui).await?,
        "v" | "video" | "camera" => toggle_camera(env, control, media, ui).await?,
        "s" | "speaker" => {
            ui.speaker_enabled = !ui.speaker_enabled;
            audio.playback_token = audio.playback.clear()?;
            ui.levels.playback_enabled(ui.speaker_enabled);
            ui.levels.notice(if ui.speaker_enabled {
                "Local speaker enabled."
            } else {
                "Local speaker disabled; participant meters still measure incoming audio."
            });
        }
        "p" | "participants" => {
            let mut text = String::from("Participants:\n");
            if let Some(view) = control.call.as_ref().filter(|view| view.call_id == env.call_id) {
                for p in &view.participants {
                    let mic = match p.microphone_enabled {
                        Some(true) => "on",
                        Some(false) => "off",
                        None => "unknown",
                    };
                    let cam = match p.camera_enabled {
                        Some(true) => ", cam on",
                        Some(false) => ", cam off",
                        None => "",
                    };
                    text.push_str(&format!(
                        "{}: {:?}; mic {mic}{cam}\n",
                        super::super::levels::clean_label(&p.contact_id, 64),
                        p.membership
                    ));
                }
            }
            ui.levels.notice(text.trim_end());
        }
        "?" | "help" => ui.levels.notice(&format!("{CALL_KEYS}\ni searches contacts; invite CONTACT_ID [...] sends selected IDs.\nd lists devices; d input NUMBER / d output NUMBER selects one.")),
        _ => run_interaction(env, control, audio, ui, trimmed).await?,
    }
    Ok(None)
}

async fn toggle_microphone(
    env: &CallEnv<'_>,
    control: &mut Control,
    audio: &mut LocalAudio,
    ui: &mut CallUi,
) -> Result<()> {
    if ui
        .pending
        .values()
        .any(|(_, kind)| matches!(kind, PendingKind::Mute(_)))
    {
        ui.levels
            .notice("A microphone request is pending; audio continues.");
        return Ok(());
    }
    let old = ui.muted;
    ui.muted = !ui.muted;
    audio.discard_capture();
    ui.levels.microphone(&[], ui.muted);
    let id = request_id();
    send_json(
        &mut control.socket,
        &CallCommand::Mute {
            request_id: id.clone(),
            call_id: env.call_id.into(),
            muted: ui.muted,
        },
    )
    .await?;
    ui.pending
        .insert(id, (Instant::now(), PendingKind::Mute(old)));
    ui.levels.notice(if ui.muted {
        "Microphone muted."
    } else {
        "Microphone unmuted."
    });
    Ok(())
}

async fn toggle_camera(
    env: &CallEnv<'_>,
    control: &mut Control,
    media: Option<&MediaClient>,
    ui: &mut CallUi,
) -> Result<()> {
    if !env.intent.video_allowed {
        ui.levels
            .notice("Camera is unavailable in this voice-only call.");
        return Ok(());
    }
    if env.intent.camera_source.is_off() {
        ui.levels
            .notice("Camera source is set to off; start without --camera off.");
        return Ok(());
    }
    if ui
        .pending
        .values()
        .any(|(_, kind)| matches!(kind, PendingKind::Camera(_)))
    {
        ui.levels
            .notice("A camera request is pending; call continues.");
        return Ok(());
    }
    let old = ui.camera_enabled;
    let next = !ui.camera_enabled;
    ui.camera_enabled = next;
    if !next {
        ui.video_capture.take();
        ui.levels.set_camera(Some(false));
    } else {
        ui.levels.set_camera(Some(true));
        let failed = ensure_video_capture(
            &mut ui.video_capture,
            &mut ui.camera_enabled,
            &env.intent.camera_source,
            media,
            &mut ui.levels,
        )
        .await;
        if failed {
            return Ok(());
        }
    }
    let id = request_id();
    send_json(
        &mut control.socket,
        &CallCommand::Camera {
            request_id: id.clone(),
            call_id: env.call_id.into(),
            enabled: ui.camera_enabled,
        },
    )
    .await?;
    ui.pending
        .insert(id, (Instant::now(), PendingKind::Camera(old)));
    ui.levels.notice(if ui.camera_enabled {
        "Camera enabled."
    } else {
        "Camera disabled."
    });
    Ok(())
}

/// Contact search, invitations and device switching.
async fn run_interaction(
    env: &CallEnv<'_>,
    control: &mut Control,
    audio: &mut LocalAudio,
    ui: &mut CallUi,
    trimmed: &str,
) -> Result<()> {
    match ui.interaction.line(
        trimmed,
        env.remote,
        control
            .call
            .as_ref()
            .filter(|view| view.call_id == env.call_id),
        &AudioOptions::from(&audio.options),
        &mut ui.levels,
    ) {
        Ok(interaction::UiAction::None) => {}
        Ok(interaction::UiAction::Invite(contact_ids)) => {
            if !control.capabilities.conference_invite {
                ui.levels
                    .notice("Conference invitations unavailable on this daemon.");
                return Ok(());
            }
            let id = request_id();
            send_json(
                &mut control.socket,
                &CallCommand::Invite {
                    request_id: id.clone(),
                    call_id: env.call_id.into(),
                    contact_ids,
                },
            )
            .await?;
            ui.pending.insert(id, (Instant::now(), PendingKind::Invite));
            ui.levels
                .notice("Invitation request submitted; media continues while it completes.");
        }
        Ok(interaction::UiAction::Devices(options)) => {
            if ui.device_change.0.is_some() {
                ui.levels.notice("A device change is already preparing.");
                return Ok(());
            }
            let opts = AudioDeviceOptions::from(&options);
            ui.device_change.0 = Some(tokio::spawn(async move { LocalAudio::open(&opts).await }));
            ui.levels
                .notice("Preparing new devices; current audio remains active.");
        }
        Err(error) => ui.levels.notice(&error.to_string()),
    }
    Ok(())
}

pub(super) fn on_device_change(
    replacement: Result<LocalAudio>,
    audio: &mut LocalAudio,
    ui: &mut CallUi,
) {
    ui.device_change.0 = None;
    match replacement {
        Ok(mut replacement) => {
            replacement.discard_capture();
            let summary = replacement.startup_summary.replace('\n', "; ");
            let mut previous = std::mem::replace(audio, replacement);
            previous.request_stop();
            tokio::spawn(async move {
                let _ = previous.stop().await;
            });
            ui.levels.clear_microphone();
            ui.levels.clear_speaker();
            ui.levels
                .notice(&format!("Local audio devices changed. {summary}"));
        }
        Err(error) => ui.levels.notice(&format!(
            "Device change failed; current devices retained: {error}"
        )),
    }
}

/// One control event; `Some(true)` when the call ended.
pub(super) async fn on_call_event(
    event: CallEvent,
    env: &CallEnv<'_>,
    control: &mut Control,
    media: &mut Option<MediaClient>,
    audio: &mut LocalAudio,
    ui: &mut CallUi,
) -> Result<Option<bool>> {
    let call_id = env.call_id;
    match event {
        CallEvent::State { call: view } if view.call_id == call_id => {
            if let Some(current) = media.as_mut() {
                let _ = current.receive.roster(&view);
                current.receive_video.roster(&view);
            }
            match view.state {
                CallState::Ended => {
                    ui.levels.notice("Call ended.");
                    return Ok(Some(true));
                }
                CallState::Ending => {
                    if ui.media_closed_at.is_some() {
                        ui.media_closed_at = Some(Instant::now());
                    }
                }
                CallState::Uncertain => {
                    bail!("call outcome unknown; check calls status before retrying")
                }
                _ => {}
            }
        }
        CallEvent::TrackAdded { .. }
        | CallEvent::TrackUpdated { .. }
        | CallEvent::TrackRemoved { .. } => {
            if let Some(current) = media.as_mut() {
                current.receive_video.event(&event, call_id);
                if let Some(view) = control.call.as_ref().filter(|v| v.call_id == call_id) {
                    current.receive_video.roster(view);
                }
                if current.receive.event(&event, call_id)?
                    && matches!(event, CallEvent::TrackRemoved { .. })
                {
                    audio.playback_token = audio.playback.clear()?;
                    ui.levels.clear_speaker();
                }
            }
        }
        CallEvent::Control {
            call_id: id,
            participant_id,
            control: peer_ctrl,
        } if id == call_id => match peer_ctrl {
            wechat_core::call_types::CallControl::Camera { enabled } => {
                ui.levels.notice(&format!(
                    "{} turned camera {}.",
                    super::super::levels::clean_label(&participant_id, 32),
                    if enabled { "on" } else { "off" }
                ));
            }
            wechat_core::call_types::CallControl::Microphone { muted: peer_muted } => {
                ui.levels.notice(&format!(
                    "{} {} microphone.",
                    super::super::levels::clean_label(&participant_id, 32),
                    if peer_muted { "muted" } else { "unmuted" }
                ));
            }
        },
        CallEvent::Availability { availability } if !availability.busy => return Ok(Some(true)),
        CallEvent::CommandResult {
            request_id,
            status,
            code,
            ..
        } => {
            if let Some((_, kind)) = ui.pending.remove(&request_id) {
                if status == wechat_core::call_types::CallCommandStatus::Error {
                    match kind {
                        PendingKind::Mute(old) => {
                            ui.muted = old;
                            audio.discard_capture();
                            ui.levels.microphone(&[], ui.muted);
                        }
                        PendingKind::Camera(old) => {
                            ui.camera_enabled = old;
                            ui.levels.set_camera(Some(old));
                            if !old {
                                ui.video_capture.take();
                            } else {
                                ensure_video_capture(
                                    &mut ui.video_capture,
                                    &mut ui.camera_enabled,
                                    &env.intent.camera_source,
                                    media.as_ref(),
                                    &mut ui.levels,
                                )
                                .await;
                            }
                        }
                        PendingKind::Invite => {}
                    }
                    ui.levels.notice(&format!(
                        "Command rejected: {}",
                        serde_json::to_value(code)?
                    ));
                }
            }
        }
        CallEvent::Error { code } => bail!("call error: {}", serde_json::to_value(code)?),
        _ => {}
    }
    Ok(None)
}

/// Forget the media attachment after its socket failed and wait for `/socket`
/// to report the end.
fn lose_media(media: &mut Option<MediaClient>, ui: &mut CallUi, error: anyhow::Error) {
    *media = None;
    ui.video_capture.take();
    ui.media_closed_at.get_or_insert_with(Instant::now);
    ui.media_closed_err.get_or_insert(error);
}

pub(super) fn on_media_message(
    message: Result<Message>,
    env: &CallEnv<'_>,
    control: &mut Control,
    media: &mut Option<MediaClient>,
    audio: &mut LocalAudio,
    ui: &mut CallUi,
) -> Result<()> {
    let call_id = env.call_id;
    let message = match message {
        Ok(msg) => msg,
        Err(error) => {
            // A remote hangup closes /media and emits CallState::Ended on /socket
            // concurrently; wait briefly for /socket to report the authoritative end.
            lose_media(media, ui, error);
            return Ok(());
        }
    };
    let current = media.as_mut().context("media detached")?;
    match message {
        Message::Binary(bytes) => {
            let wire = WireMediaFrame::decode(&bytes)?;
            if wire.kind == MediaPayloadKind::PcmS16le {
                current.receive.wire_frame(
                    &wire,
                    current.attached_elapsed(),
                    |track_id, participant_id, samples| {
                        ui.levels
                            .participant_audio(track_id, participant_id, samples);
                    },
                )?;
            } else {
                let _ = current.receive_video.binary_frame(&wire);
            }
        }
        Message::Text(text) => {
            let Some(event) = wechat_call_client::transport::parse_call_event_str(&text)? else {
                return Ok(());
            };
            match &event {
                CallEvent::TrackAdded { track, .. } | CallEvent::TrackUpdated { track, .. }
                    if track.direction() == CallTrackDirection::Send =>
                {
                    control.update(&event);
                }
                CallEvent::TrackAdded { .. }
                | CallEvent::TrackUpdated { .. }
                | CallEvent::TrackRemoved { .. } => {
                    current.receive_video.event(&event, call_id);
                    if let Some(view) = control.call.as_ref().filter(|v| v.call_id == call_id) {
                        current.receive_video.roster(view);
                    }
                    if current.receive.event(&event, call_id)?
                        && matches!(event, CallEvent::TrackRemoved { .. })
                    {
                        audio.playback_token = audio.playback.clear()?;
                        ui.levels.clear_speaker();
                    }
                }
                CallEvent::VideoKeyframeRequested { .. } => {
                    if let Some(capture) = ui.video_capture.as_mut() {
                        let _ = capture.request_keyframe();
                    }
                }
                CallEvent::Error { code } => {
                    bail!("media error: {}", serde_json::to_value(code)?)
                }
                _ => bail!("unexpected media lifecycle event"),
            }
        }
        _ => bail!("unexpected call media message"),
    }
    Ok(())
}

/// Meter refresh and pending-command expiry; an error once closed media
/// outlived its grace period.
pub(super) fn on_meter_tick(media: &mut Option<MediaClient>, ui: &mut CallUi) -> Result<()> {
    if media_closed_grace_expired(ui.media_closed_at, Instant::now()) {
        return Err(ui
            .media_closed_err
            .take()
            .unwrap_or_else(|| anyhow::anyhow!("call media socket closed")));
    }
    if let Some(current) = media.as_mut() {
        let _ = current.receive_video.poll_decoded();
    }
    ui.levels
        .refresh_with_video(media.as_ref().map(|m| &m.receive_video));
    let expired = ui
        .pending
        .iter()
        .filter(|(_, (started, _))| started.elapsed() > Duration::from_secs(30))
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    for id in expired {
        ui.pending.remove(&id);
        ui.levels.notice("Command outcome uncertain; no retry was made. Check the roster/status before submitting again.");
    }
    Ok(())
}

/// Send one audio frame and any camera frame, and play due audio.
pub(super) async fn on_audio_tick(
    env: &CallEnv<'_>,
    media: &mut Option<MediaClient>,
    audio: &mut LocalAudio,
    ui: &mut CallUi,
) -> Result<()> {
    let format = env.format;
    let samples = audio.frame(format.samples_per_frame(), ui.muted)?;
    if let Some(current_media) = media.as_mut() {
        for mixed in current_media
            .receive
            .render_due(current_media.attached_elapsed())?
        {
            if ui.speaker_enabled {
                let mixed = mixed
                    .iter()
                    .map(|s| f32::from(*s) / 32768.0)
                    .collect::<Vec<_>>();
                match audio
                    .playback
                    .enqueue(audio.playback_token, &mixed, format.sample_rate())
                {
                    Ok(()) => ui.levels.speaker(&mixed),
                    Err(AudioError::QueueFull) => {
                        audio.playback_token = audio.playback.clear()?;
                        ui.levels.clear_speaker();
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
        ui.levels.microphone(&samples, ui.muted);
        if let Err(error) = current_media.send_pcm(&samples, format).await {
            lose_media(media, ui, error);
            return Ok(());
        }
        let camera_pending = ui
            .pending
            .values()
            .any(|(_, kind)| matches!(kind, PendingKind::Camera(_)));
        if ui.camera_enabled && !camera_pending {
            if let Some(frame) = ui.video_capture.as_mut().and_then(|c| c.try_recv()) {
                if let Err(error) = current_media.send_video(&frame).await {
                    lose_media(media, ui, error);
                    return Ok(());
                }
            }
        }
        if current_media.receive_video.poll_decoded() {
            ui.levels.mark_video_dirty();
        }
        ui.levels.draw_video_if_due(&current_media.receive_video);
    }
    Ok(())
}
