//! How the foreground session applies control socket events: command results,
//! call state, availability and track changes.
use super::session_loop::{SessionEnv, SessionState};
use super::*;

pub(super) async fn handle_control_event(
    event: &CallEvent,
    env: &SessionEnv<'_>,
    control: &mut Control,
    audio_io: &mut CallAudioIo,
    state: &mut SessionState,
) {
    let bus = env.bus;
    match event {
        CallEvent::CommandResult {
            request_id: rid,
            status,
            call_id,
            owner_token,
            code,
        } => {
            let Some(req) = state.pending.remove(rid) else {
                return;
            };
            if *status == CallCommandStatus::Error {
                reject_pending(req, code, env, control, audio_io, state).await;
                return;
            }
            accept_pending(req, call_id, owner_token, env, control, state).await;
        }
        CallEvent::State { call: view } => apply_call_state(view, env, control, state).await,
        CallEvent::Availability { availability } if !availability.busy => {
            if state.active_call.is_some() {
                finalize_active_call(
                    &mut state.active_call,
                    bus,
                    &mut state.last_media_report,
                    &mut state.rec_jobs,
                    CallEnd::at(CallState::Ended),
                );
            }
            bus.publish_media(None);
            if state.desired_ready
                && !matches!(state.ready_scope, Some(CallReadyScope::All))
                && !state
                    .pending
                    .values()
                    .any(|p| matches!(p.kind, PendingKind::Ready { .. }))
            {
                // Restore full readiness scope once idle.
                let before = bus.current_seq();
                let _ = submit_ready(
                    control,
                    &mut state.pending,
                    true,
                    CallReadyScope::All,
                    env.receive_codec,
                    false,
                    false,
                    None,
                    before,
                    None,
                )
                .await;
            }
        }
        CallEvent::TrackAdded { call_id: id, track }
        | CallEvent::TrackUpdated { call_id: id, track } => {
            if let Some(call) = state.active_call.as_mut().filter(|c| &c.call_id == id) {
                if track.direction() == CallTrackDirection::Receive {
                    call.inspector.upsert_receive_track(track);
                }
                if let Some(media) = call.media.as_mut() {
                    media.receive_video.event(event, &call.call_id);
                    if let Some(view) = control.call.as_ref().filter(|v| v.call_id == call.call_id)
                    {
                        media.receive_video.roster(view);
                        call.inspector.apply_roster(view);
                    }
                    let _ = media.receive.event(event, &call.call_id);
                }
            }
        }
        CallEvent::TrackRemoved {
            call_id: id,
            track_id,
            ..
        } => {
            if let Some(call) = state.active_call.as_mut().filter(|c| &c.call_id == id) {
                call.inspector.mark_receive_track_removed(*track_id);
                if let Some(media) = call.media.as_mut() {
                    media.receive_video.event(event, &call.call_id);
                    if media.receive.event(event, &call.call_id).unwrap_or(false) {
                        let _ = audio_io.clear_playback();
                    }
                }
            }
        }
        CallEvent::ParticipantUpdated { call_id: id, .. } => {
            if let Some(call) = state.active_call.as_mut().filter(|c| &c.call_id == id) {
                if let Some(view) = control.call.as_ref().filter(|v| v.call_id == call.call_id) {
                    call.inspector.apply_roster(view);
                    if let Some(media) = call.media.as_mut() {
                        let _ = media.receive.roster(view);
                        media.receive_video.roster(view);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Undo what a rejected command staged and report the rejection.
async fn reject_pending(
    mut req: PendingRequest,
    code: &Option<wechat_core::call_types::CallErrorCode>,
    env: &SessionEnv<'_>,
    control: &mut Control,
    audio_io: &mut CallAudioIo,
    state: &mut SessionState,
) {
    let bus = env.bus;
    let code_str = serde_json::to_value(code)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "command_rejected".into());
    match req.kind {
        PendingKind::Ready {
            initial,
            for_waiting_offer,
            ..
        } => {
            if initial {
                state.startup_ready_error = Some(code_str.clone());
                bus.emit(json!({
                    "type": "session.error",
                    "message": format!("initial call.ready rejected: {code_str}"),
                }));
            }
            if for_waiting_offer {
                if let Some(staged) = state.waiting_offer.take() {
                    let _ = staged.reply.send(Err(anyhow!(
                        "call readiness rejected while preparing offer: {code_str}"
                    )));
                }
            }
        }
        PendingKind::Mute { old_muted, .. } => {
            if let Some(call) = state.active_call.as_mut() {
                call.muted = old_muted;
                audio_io.discard_capture();
            }
        }
        PendingKind::Camera { old_enabled, .. } => {
            if let Some(call) = state.active_call.as_mut() {
                call.camera_enabled = old_enabled;
                if !old_enabled {
                    call.video_capture.take();
                } else {
                    let _ = start_session_video_capture(
                        call,
                        &state.current_video_source,
                        control,
                        bus,
                    )
                    .await;
                }
            }
        }
        PendingKind::Hangup => {
            if let Some(call) = state.active_call.as_mut() {
                rollback_failed_hangup(call, &state.current_video_source, control, bus).await;
                for waiter in call.end_waiters.drain(..) {
                    let _ = waiter.send(Err(anyhow!("hangup rejected: {code_str}")));
                }
            }
        }
        _ => {}
    }
    if let Some(reply) = req.reply.take() {
        let _ = reply.send(Err(anyhow!("call command rejected: {code_str}")));
    }
}

/// Apply an accepted command and reply to whoever sent it.
async fn accept_pending(
    mut req: PendingRequest,
    call_id: &Option<String>,
    owner_token: &Option<String>,
    env: &SessionEnv<'_>,
    control: &mut Control,
    state: &mut SessionState,
) {
    match req.kind {
        PendingKind::Ready {
            scope: next_scope,
            initial,
            followup,
            ..
        } => {
            state.ready_scope = next_scope;
            if initial {
                state.startup_ready_error = None;
            }
            if let Some(action) = followup {
                let _ = submit_staged_action(
                    control,
                    &mut state.pending,
                    *action,
                    req.event_seq_before,
                    req.reply.take(),
                )
                .await;
            } else if let Some(reply) = req.reply.take() {
                let _ = reply.send(Ok(json!({
                    "ready": matches!(state.ready_scope, Some(CallReadyScope::All)),
                    "eventSeq": req.event_seq_before,
                })));
            }
        }
        PendingKind::Dial {
            is_conference,
            video_allowed,
            muted,
            camera_enabled,
        } => {
            let claim = CallClaim {
                is_conference,
                video_allowed,
                muted,
                camera_enabled,
                event_seq_before: req.event_seq_before,
                reply: req.reply.take(),
            };
            claim_call(claim, call_id, owner_token, env, control, state);
        }
        PendingKind::Answer {
            video_allowed,
            muted,
            camera_enabled,
        } => {
            let claim = CallClaim {
                is_conference: false,
                video_allowed,
                muted,
                camera_enabled,
                event_seq_before: req.event_seq_before,
                reply: req.reply.take(),
            };
            claim_call(claim, call_id, owner_token, env, control, state);
        }
        PendingKind::Reject => {
            if let Some(reply) = req.reply.take() {
                let _ = reply.send(Ok(json!({
                    "rejected": true,
                    "eventSeq": req.event_seq_before,
                })));
            }
        }
        PendingKind::Hangup => {
            // `end_waiters` will be resolved once CallState::Ended / !busy arrives.
        }
        PendingKind::Mute { new_muted, .. } => {
            if let Some(reply) = req.reply.take() {
                let _ = reply.send(Ok(json!({
                    "callId": state.active_call.as_ref().map(|c| c.call_id.as_str()),
                    "muted": new_muted,
                    "eventSeq": req.event_seq_before,
                })));
            }
        }
        PendingKind::Camera { new_enabled, .. } => {
            if let Some(reply) = req.reply.take() {
                let _ = reply.send(Ok(json!({
                    "callId": state.active_call.as_ref().map(|c| c.call_id.as_str()),
                    "cameraEnabled": new_enabled,
                    "eventSeq": req.event_seq_before,
                })));
            }
        }
        PendingKind::Watch { enabled, track } => {
            if let Some(reply) = req.reply.take() {
                let _ = reply.send(Ok(json!({
                    "callId": state.active_call.as_ref().map(|c| c.call_id.as_str()),
                    "watching": enabled,
                    "track": track,
                    "eventSeq": req.event_seq_before,
                })));
            }
        }
        PendingKind::Invite => {
            if let Some(reply) = req.reply.take() {
                let _ = reply.send(Ok(json!({
                    "callId": state.active_call.as_ref().map(|c| c.call_id.as_str()),
                    "submitted": true,
                    "eventSeq": req.event_seq_before,
                })));
            }
        }
        PendingKind::ClearAudio | PendingKind::ClearVideo => {
            if let Some(reply) = req.reply.take() {
                let _ = reply.send(Ok(json!({
                    "callId": state.active_call.as_ref().map(|c| c.call_id.as_str()),
                    "cleared": true,
                    "eventSeq": req.event_seq_before,
                })));
            }
        }
    }
}

/// An accepted dial, conference start or join, or answer.
struct CallClaim {
    is_conference: bool,
    video_allowed: bool,
    muted: bool,
    camera_enabled: bool,
    event_seq_before: u64,
    reply: Option<oneshot::Sender<Result<Value>>>,
}

/// Take ownership of the claimed call, start its automatic recording and reply.
fn claim_call(
    claim: CallClaim,
    call_id: &Option<String>,
    owner_token: &Option<String>,
    env: &SessionEnv<'_>,
    control: &Control,
    state: &mut SessionState,
) {
    let bus = env.bus;
    let CallClaim {
        is_conference,
        video_allowed,
        muted,
        camera_enabled,
        event_seq_before,
        reply,
    } = claim;
    let (Some(cid), Some(token)) = (call_id.clone(), owner_token.clone()) else {
        if let Some(reply) = reply {
            let _ = reply.send(Err(anyhow!(
                "call claim accepted without callId/ownerToken"
            )));
        }
        return;
    };
    bus.publish_media(None);
    let mut inspector = CallMediaInspector::new(control.format.sample_rate);
    if let Some(rec_root) = &env.options.record_dir {
        let rec_dir = state.rec_jobs.next_auto_dir(rec_root, &cid);
        match inspector.start_recording(rec_dir) {
            Ok(report) => {
                bus.emit(json!({
                    "type": "recording.started",
                    "callId": cid,
                    "recording": report,
                }));
            }
            Err(err) => {
                bus.emit(json!({
                    "type": "session.error",
                    "message": format!("failed to start recording: {err}"),
                }));
            }
        }
    }
    state.active_call = Some(ActiveSessionCall {
        call_id: cid.clone(),
        owner_token: token,
        is_conference,
        video_allowed,
        muted,
        camera_enabled: video_allowed && camera_enabled,
        media: None,
        video_capture: None,
        media_closed_at: None,
        media_closed_err: None,
        media_attach_failed: false,
        inspector,
        last_snapshot_at: Instant::now(),
        stopping: false,
        pending_hangup: false,
        hangup_started_at: None,
        end_waiters: Vec::new(),
    });
    if let Some(reply) = reply {
        let _ = reply.send(Ok(json!({
            "callId": cid,
            "isConference": is_conference,
            "videoAllowed": video_allowed,
            "muted": muted,
            "cameraEnabled": video_allowed && camera_enabled,
            "eventSeq": event_seq_before,
        })));
    }
}

/// Follow the owned call's state: finish it when it ends and send a hangup that
/// waited for the call's revision.
async fn apply_call_state(
    view: &wechat_core::call_types::CallView,
    env: &SessionEnv<'_>,
    control: &mut Control,
    state: &mut SessionState,
) {
    let bus = env.bus;
    let mut deferred_hangup_cmd: Option<CallCommand> = None;
    if let Some(call) = state
        .active_call
        .as_mut()
        .filter(|c| c.call_id == view.call_id)
    {
        call.inspector.apply_roster(view);
        if let Some(media) = call.media.as_mut() {
            let _ = media.receive.roster(view);
            media.receive_video.roster(view);
        }
        match view.state {
            CallState::Ended | CallState::Uncertain => {
                finalize_active_call(
                    &mut state.active_call,
                    bus,
                    &mut state.last_media_report,
                    &mut state.rec_jobs,
                    CallEnd::at(view.state),
                );
            }
            CallState::Ending => {
                call.pending_hangup = false;
                call.video_capture.take();
                if call.media_closed_at.is_some() {
                    call.media_closed_at = Some(Instant::now());
                }
            }
            _ => {
                if call.pending_hangup {
                    call.pending_hangup = false;
                    let rid = request_id();
                    deferred_hangup_cmd = Some(
                        if view.direction == CallDirection::Outgoing
                            && matches!(view.state, CallState::Dialing | CallState::Ringing)
                        {
                            CallCommand::Cancel {
                                request_id: rid,
                                call_id: call.call_id.clone(),
                                expected_revision: view.revision,
                            }
                        } else {
                            CallCommand::Hangup {
                                request_id: rid,
                                call_id: call.call_id.clone(),
                                expected_revision: view.revision,
                            }
                        },
                    );
                }
            }
        }
    }
    if let Some(cmd) = deferred_hangup_cmd {
        let rid = cmd.request_id().to_owned();
        let before_seq = bus.current_seq();
        match send_json(&mut control.socket, &cmd).await {
            Ok(()) => {
                state.pending.insert(
                    rid,
                    PendingRequest {
                        kind: PendingKind::Hangup,
                        event_seq_before: before_seq,
                        reply: None,
                        sent_at: Instant::now(),
                    },
                );
            }
            Err(err) => {
                if let Some(call) = state.active_call.as_mut() {
                    rollback_failed_hangup(call, &state.current_video_source, control, bus).await;
                    for waiter in call.end_waiters.drain(..) {
                        let _ = waiter.send(Err(anyhow!("{err:#}")));
                    }
                }
            }
        }
    }
}
