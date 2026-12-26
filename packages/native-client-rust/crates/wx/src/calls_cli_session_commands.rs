//! The operations of a foreground call session (`wx calls session`), one
//! function per operation. `handle_engine_command` in `calls_cli_session.rs`
//! reads the operation name and calls the matching function here.
use super::*;

/// `status`: the session, daemon and local call state.
pub(super) fn report_status(
    ctx: CommandContext<'_>,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let now = Instant::now();
    let media_report = ctx
        .active_call
        .as_ref()
        .map(|c| c.inspector.report(now))
        .or_else(|| ctx.last_media_report.clone());
    let local = match ctx.active_call.as_ref() {
        Some(call) => json!({
            "owned": true,
            "callId": call.call_id,
            "isConference": call.is_conference,
            "videoAllowed": call.video_allowed,
            "muted": call.muted,
            "cameraEnabled": call.camera_enabled,
            "mediaAttached": call.media.is_some(),
        }),
        None => json!({
            "owned": false,
            "callId": Value::Null,
            "muted": false,
            "cameraEnabled": false,
            "mediaAttached": false,
        }),
    };
    let _ = reply.send(Ok(json!({
        "session": {
            "name": ctx.options.name,
            "pid": std::process::id(),
            "dir": ctx.session_dir,
            "account": ctx.account,
            "endpoint": ctx.endpoint,
            "clientId": ctx.control.client_id,
            "ready": matches!(ctx.ready_scope, Some(CallReadyScope::All)),
            "readyError": ctx.startup_ready_error,
            "eventSeq": before_seq,
            "audioSource": ctx.audio_io.input_spec().label(),
            "audioSink": ctx.audio_io.output_spec().label(),
            "videoSource": ctx.current_video_source.label(),
            "receiveVideoCodec": ctx.options.receive_video_codec,
        },
        "capabilities": ctx.control.capabilities,
        "availability": ctx.control.availability,
        "offer": ctx.control.offer,
        "pendingOffer": ctx.control.pending_offer,
        "conferenceInvitations": ctx.control.conference_invitations,
        "call": ctx.control.call,
        "peerStatus": ctx.control.peer_status,
        "local": local,
        "media": media_report,
        "lastRecording": ctx.last_recording,
    })));
}

/// `ready`: turn readiness for incoming calls on or off.
pub(super) async fn set_ready(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let enable = request
        .get("ready")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    *ctx.desired_ready = enable;
    if let Err(err) = submit_ready(
        ctx.control,
        ctx.pending,
        enable,
        CallReadyScope::All,
        ctx.receive_codec,
        false,
        false,
        None,
        before_seq,
        Some(reply),
    )
    .await
    {
        let _ = ctx
            .bus
            .emit(json!({"type": "session.error", "message": err.to_string()}));
    }
}

/// `dial`: start a direct call.
pub(super) async fn dial(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let contact = match request
        .get("contact")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        Some(c) => c.to_owned(),
        None => {
            let _ = reply.send(Err(anyhow!("contact is required")));
            return;
        }
    };
    let is_video = request
        .get("video")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let muted = request
        .get("muted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let camera_off = request
        .get("cameraOff")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !ctx.control.capabilities.direct_audio {
        let _ = reply.send(Err(anyhow!("direct calling unavailable on this daemon")));
        return;
    }
    let call_type = if is_video {
        if !ctx.control.capabilities.direct_video {
            let _ = reply.send(Err(anyhow!(
                "direct video calling unavailable on this daemon"
            )));
            return;
        }
        CallType::Video
    } else {
        CallType::Voice
    };
    if ctx.control.availability.busy || ctx.active_call.is_some() {
        let _ = reply.send(Err(anyhow!(
            "busy: the daemon already has an ongoing or unresolved call"
        )));
        return;
    }
    if let Err(err) = apply_media_overrides(
        &request,
        ctx.audio_io,
        ctx.current_video_source,
        ctx.audio_format,
    )
    .await
    {
        let _ = reply.send(Err(err));
        return;
    }
    let camera_enabled =
        call_type == CallType::Video && !camera_off && !ctx.current_video_source.is_off();
    let staged = StagedAction::Dial {
        contact,
        call_type,
        muted,
        camera_enabled,
    };
    if let Err(err) = submit_ready_or_action(
        ctx.control,
        ctx.pending,
        ctx.ready_scope.as_ref(),
        *ctx.desired_ready,
        CallReadyScope::Outgoing,
        ctx.receive_codec,
        staged,
        before_seq,
        reply,
    )
    .await
    {
        ctx.bus
            .emit(json!({"type": "session.error", "message": err.to_string()}));
    }
}

/// `answer`: answer the current offer, or promote a pending one and answer once it is offered.
pub(super) async fn answer(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let call_id = request
        .get("callId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let muted = request
        .get("muted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let camera_off = request
        .get("cameraOff")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if let Some(offer) = ctx
        .control
        .offer
        .as_ref()
        .filter(|o| call_id.as_deref().is_none_or(|id| id == o.call_id))
        .cloned()
    {
        if let Err(err) = apply_media_overrides(
            &request,
            ctx.audio_io,
            ctx.current_video_source,
            ctx.audio_format,
        )
        .await
        {
            let _ = reply.send(Err(err));
            return;
        }
        let is_video = offer.call_type == CallType::Video && ctx.control.capabilities.direct_video;
        let camera_enabled = is_video && !camera_off && !ctx.current_video_source.is_off();
        let staged = StagedAction::Answer {
            call_id: Some(offer.call_id.clone()),
            muted,
            camera_off: !camera_enabled,
        };
        if let Err(err) = submit_ready_or_action(
            ctx.control,
            ctx.pending,
            ctx.ready_scope.as_ref(),
            *ctx.desired_ready,
            CallReadyScope::Offer {
                call_id: offer.call_id,
                expected_revision: offer.revision,
            },
            ctx.receive_codec,
            staged,
            before_seq,
            reply,
        )
        .await
        {
            ctx.bus
                .emit(json!({"type": "session.error", "message": err.to_string()}));
        }
    } else if let Some(pending_offer) = ctx
        .control
        .pending_offer
        .as_ref()
        .filter(|o| call_id.as_deref().is_none_or(|id| id == o.call_id))
        .cloned()
    {
        if let Err(err) = apply_media_overrides(
            &request,
            ctx.audio_io,
            ctx.current_video_source,
            ctx.audio_format,
        )
        .await
        {
            let _ = reply.send(Err(err));
            return;
        }
        // Promote the pending offer via Ready(Offer) and answer once CallEvent::Offered arrives.
        let scope = CallReadyScope::Offer {
            call_id: pending_offer.call_id.clone(),
            expected_revision: pending_offer.revision,
        };
        *ctx.waiting_offer = Some(WaitingPendingOffer {
            call_id: pending_offer.call_id,
            muted,
            camera_off,
            event_seq_before: before_seq,
            reply,
            deadline: Instant::now() + Duration::from_secs(30),
        });
        if let Err(err) = submit_ready(
            ctx.control,
            ctx.pending,
            true,
            scope,
            ctx.receive_codec,
            false,
            true,
            None,
            before_seq,
            None,
        )
        .await
        {
            if let Some(staged) = ctx.waiting_offer.take() {
                let _ = staged.reply.send(Err(err));
            }
        }
    } else {
        let _ = reply.send(Err(anyhow!(
            "offer_expired: no matching current incoming call offer"
        )));
    }
}

/// `reject`: reject the current incoming offer.
pub(super) async fn reject(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let call_id = request.get("callId").and_then(Value::as_str);
    let Some(offer) = ctx
        .control
        .offer
        .as_ref()
        .filter(|o| call_id.is_none_or(|id| id == o.call_id))
        .cloned()
    else {
        let _ = reply.send(Err(anyhow!(
            "offer_expired: no matching current incoming call offer to reject"
        )));
        return;
    };
    let rid = request_id();
    match send_json(
        &mut ctx.control.socket,
        &CallCommand::Reject {
            request_id: rid.clone(),
            call_id: offer.call_id,
            expected_revision: offer.revision,
        },
    )
    .await
    {
        Ok(()) => {
            ctx.pending.insert(
                rid,
                PendingRequest {
                    kind: PendingKind::Reject,
                    event_seq_before: before_seq,
                    reply: Some(reply),
                    sent_at: Instant::now(),
                },
            );
        }
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

/// `hangup`: end, cancel or wait for the end of the owned call.
pub(super) async fn hangup(
    ctx: CommandContext<'_>,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_mut() else {
        let _ = reply.send(Ok(json!({
            "callId": Value::Null,
            "hadCall": false,
            "ended": true,
            "state": Value::Null,
            "eventSeq": before_seq,
        })));
        return;
    };
    call.video_capture.take();
    call.stopping = true;
    let view = ctx
        .control
        .call
        .as_ref()
        .filter(|v| v.call_id == call.call_id)
        .cloned();
    match view {
        Some(view) if view.state == CallState::Ended => {
            call.end_waiters.push(reply);
            finalize_active_call(
                ctx.active_call,
                ctx.bus,
                ctx.last_media_report,
                ctx.rec_jobs,
                CallEnd::at(CallState::Ended),
            );
        }
        Some(view) if view.state == CallState::Ending => {
            call.hangup_started_at.get_or_insert_with(Instant::now);
            call.end_waiters.push(reply);
        }
        Some(view) => {
            let rid = request_id();
            let cmd = if view.direction == CallDirection::Outgoing
                && matches!(view.state, CallState::Dialing | CallState::Ringing)
            {
                CallCommand::Cancel {
                    request_id: rid.clone(),
                    call_id: call.call_id.clone(),
                    expected_revision: view.revision,
                }
            } else {
                CallCommand::Hangup {
                    request_id: rid.clone(),
                    call_id: call.call_id.clone(),
                    expected_revision: view.revision,
                }
            };
            match send_json(&mut ctx.control.socket, &cmd).await {
                Ok(()) => {
                    call.hangup_started_at = Some(Instant::now());
                    call.end_waiters.push(reply);
                    ctx.pending.insert(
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
                    rollback_failed_hangup(call, ctx.current_video_source, ctx.control, ctx.bus)
                        .await;
                    let _ = reply.send(Err(err));
                }
            }
        }
        None => {
            // Claim accepted but CallEvent::State hasn't arrived yet; defer Cancel/Hangup
            // until the first CallEvent::State delivers the authoritative state and revision.
            call.pending_hangup = true;
            call.hangup_started_at = Some(Instant::now());
            call.end_waiters.push(reply);
        }
    }
}

/// `conference.start`: start a group conference call.
pub(super) async fn start_conference(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let group = match request
        .get("group")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        Some(g) => g.to_owned(),
        None => {
            let _ = reply.send(Err(anyhow!("group is required")));
            return;
        }
    };
    let invitees: Vec<String> = request
        .get("invitees")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if invitees.is_empty() {
        let _ = reply.send(Err(anyhow!("at least one invitee is required")));
        return;
    }
    let is_video = request
        .get("video")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let muted = request
        .get("muted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let camera_off = request
        .get("cameraOff")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !ctx.control.capabilities.conference_create || !ctx.control.capabilities.conference_audio {
        let _ = reply.send(Err(anyhow!(
            "conference creation/audio unavailable on this daemon"
        )));
        return;
    }
    let call_type = if is_video {
        if !ctx.control.capabilities.conference_video {
            let _ = reply.send(Err(anyhow!("conference video unavailable on this daemon")));
            return;
        }
        CallType::Video
    } else {
        CallType::Voice
    };
    if ctx.control.availability.busy || ctx.active_call.is_some() {
        let _ = reply.send(Err(anyhow!(
            "busy: the account already has an ongoing or unresolved call"
        )));
        return;
    }
    if let Err(err) = apply_media_overrides(
        &request,
        ctx.audio_io,
        ctx.current_video_source,
        ctx.audio_format,
    )
    .await
    {
        let _ = reply.send(Err(err));
        return;
    }
    let camera_enabled =
        call_type == CallType::Video && !camera_off && !ctx.current_video_source.is_off();
    let staged = StagedAction::ConferenceStart {
        group,
        invitees,
        call_type,
        muted,
        camera_enabled,
    };
    if let Err(err) = submit_ready_or_action(
        ctx.control,
        ctx.pending,
        ctx.ready_scope.as_ref(),
        *ctx.desired_ready,
        CallReadyScope::Outgoing,
        ctx.receive_codec,
        staged,
        before_seq,
        reply,
    )
    .await
    {
        ctx.bus
            .emit(json!({"type": "session.error", "message": err.to_string()}));
    }
}

/// `conference.join`: join a group conference call from its invitation.
pub(super) async fn join_conference(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let group = match request
        .get("group")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        Some(g) => g,
        None => {
            let _ = reply.send(Err(anyhow!("group is required")));
            return;
        }
    };
    let invitation_id = request.get("invitationId").and_then(Value::as_str);
    let is_video = request
        .get("video")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let muted = request
        .get("muted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let camera_off = request
        .get("cameraOff")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !ctx.control.capabilities.conference_join || !ctx.control.capabilities.conference_audio {
        let _ = reply.send(Err(anyhow!(
            "conference joining/audio unavailable on this daemon"
        )));
        return;
    }
    if is_video && !ctx.control.capabilities.conference_video {
        let _ = reply.send(Err(anyhow!("conference video unavailable on this daemon")));
        return;
    }
    if ctx.control.availability.busy || ctx.active_call.is_some() {
        let _ = reply.send(Err(anyhow!(
            "busy: the account already has an ongoing or unresolved call"
        )));
        return;
    }
    let matching: Vec<&CallConferenceInvitation> = ctx
        .control
        .conference_invitations
        .iter()
        .filter(|inv| {
            inv.group_id == group && invitation_id.is_none_or(|id| inv.invitation_id == id)
        })
        .collect();
    let invitation = match matching.as_slice() {
        [] => {
            let _ = reply.send(Err(anyhow!(
                "no current conference invitation for group {group:?}"
            )));
            return;
        }
        [one] => (*one).clone(),
        _ => {
            let _ = reply.send(Err(anyhow!(
                "more than one conference invitation for group {group:?}; pass --invitation-id"
            )));
            return;
        }
    };
    if let Err(err) = apply_media_overrides(
        &request,
        ctx.audio_io,
        ctx.current_video_source,
        ctx.audio_format,
    )
    .await
    {
        let _ = reply.send(Err(err));
        return;
    }
    let camera_enabled = is_video && !camera_off && !ctx.current_video_source.is_off();
    let staged = StagedAction::ConferenceJoin {
        invitation,
        muted,
        camera_enabled,
    };
    if let Err(err) = submit_ready_or_action(
        ctx.control,
        ctx.pending,
        ctx.ready_scope.as_ref(),
        *ctx.desired_ready,
        CallReadyScope::Outgoing,
        ctx.receive_codec,
        staged,
        before_seq,
        reply,
    )
    .await
    {
        ctx.bus
            .emit(json!({"type": "session.error", "message": err.to_string()}));
    }
}

/// `conference.invite`: invite contacts to the owned call.
pub(super) async fn invite_to_conference(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_ref() else {
        let _ = reply.send(Err(anyhow!("no active owned call")));
        return;
    };
    if !ctx.control.capabilities.conference_invite {
        let _ = reply.send(Err(anyhow!(
            "conference invitations unavailable on this daemon"
        )));
        return;
    }
    let contacts: Vec<String> = request
        .get("contacts")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if contacts.is_empty() {
        let _ = reply.send(Err(anyhow!("at least one contact is required")));
        return;
    }
    let rid = request_id();
    match send_json(
        &mut ctx.control.socket,
        &CallCommand::Invite {
            request_id: rid.clone(),
            call_id: call.call_id.clone(),
            contact_ids: contacts,
        },
    )
    .await
    {
        Ok(()) => {
            ctx.pending.insert(
                rid,
                PendingRequest {
                    kind: PendingKind::Invite,
                    event_seq_before: before_seq,
                    reply: Some(reply),
                    sent_at: Instant::now(),
                },
            );
        }
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

/// `mute`: mute or unmute the owned call.
pub(super) async fn set_muted(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_mut() else {
        let _ = reply.send(Err(anyhow!("no active owned call to mute/unmute")));
        return;
    };
    let new_muted = request
        .get("muted")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let old_muted = call.muted;
    call.muted = new_muted;
    ctx.audio_io.discard_capture();
    let rid = request_id();
    match send_json(
        &mut ctx.control.socket,
        &CallCommand::Mute {
            request_id: rid.clone(),
            call_id: call.call_id.clone(),
            muted: new_muted,
        },
    )
    .await
    {
        Ok(()) => {
            ctx.pending.insert(
                rid,
                PendingRequest {
                    kind: PendingKind::Mute {
                        old_muted,
                        new_muted,
                    },
                    event_seq_before: before_seq,
                    reply: Some(reply),
                    sent_at: Instant::now(),
                },
            );
        }
        Err(err) => {
            call.muted = old_muted;
            let _ = reply.send(Err(err));
        }
    }
}

/// `camera`: turn the camera on or off in the owned call.
pub(super) async fn set_camera(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_mut() else {
        let _ = reply.send(Err(anyhow!("no active owned call")));
        return;
    };
    if !call.video_allowed {
        let _ = reply.send(Err(anyhow!(
            "camera is unavailable in this voice-only call"
        )));
        return;
    }
    let enabled = request
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if enabled && ctx.current_video_source.is_off() {
        let _ = reply.send(Err(anyhow!(
            "video source is set to off; switch it with `wx calls session video <SOURCE>` first"
        )));
        return;
    }
    let old_enabled = call.camera_enabled;
    call.camera_enabled = enabled;
    if !enabled {
        call.video_capture.take();
    } else if let Err(err) =
        start_session_video_capture(call, ctx.current_video_source, ctx.control, ctx.bus).await
    {
        call.camera_enabled = old_enabled;
        let _ = reply.send(Err(err));
        return;
    }
    let rid = request_id();
    match send_json(
        &mut ctx.control.socket,
        &CallCommand::Camera {
            request_id: rid.clone(),
            call_id: call.call_id.clone(),
            enabled,
        },
    )
    .await
    {
        Ok(()) => {
            ctx.pending.insert(
                rid,
                PendingRequest {
                    kind: PendingKind::Camera {
                        old_enabled,
                        new_enabled: enabled,
                    },
                    event_seq_before: before_seq,
                    reply: Some(reply),
                    sent_at: Instant::now(),
                },
            );
        }
        Err(err) => {
            call.camera_enabled = old_enabled;
            if !old_enabled {
                call.video_capture.take();
            }
            let _ = reply.send(Err(err));
        }
    }
}

/// `watch`: start or stop receiving a remote video track.
pub(super) async fn watch_video(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_ref() else {
        let _ = reply.send(Err(anyhow!("no active owned call")));
        return;
    };
    if !call.video_allowed {
        let _ = reply.send(Err(anyhow!("this call has no video")));
        return;
    }
    let enabled = request
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let track = match request.get("track").filter(|value| !value.is_null()) {
        None => None,
        Some(value) => match value.as_u64().and_then(|id| u32::try_from(id).ok()) {
            Some(id) => Some(id),
            None => {
                let _ = reply.send(Err(anyhow!("invalid track ID")));
                return;
            }
        },
    };
    let rid = request_id();
    match send_json(
        &mut ctx.control.socket,
        &CallCommand::Watch {
            request_id: rid.clone(),
            call_id: call.call_id.clone(),
            enabled,
            track_id: track,
        },
    )
    .await
    {
        Ok(()) => {
            ctx.pending.insert(
                rid,
                PendingRequest {
                    kind: PendingKind::Watch { enabled, track },
                    event_seq_before: before_seq,
                    reply: Some(reply),
                    sent_at: Instant::now(),
                },
            );
        }
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

/// `clear_audio`: drop queued outgoing audio.
pub(super) async fn clear_audio(
    ctx: CommandContext<'_>,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_ref() else {
        let _ = reply.send(Err(anyhow!("no active owned call")));
        return;
    };
    let rid = request_id();
    match send_json(
        &mut ctx.control.socket,
        &CallCommand::ClearAudio {
            request_id: rid.clone(),
            call_id: call.call_id.clone(),
        },
    )
    .await
    {
        Ok(()) => {
            ctx.pending.insert(
                rid,
                PendingRequest {
                    kind: PendingKind::ClearAudio,
                    event_seq_before: before_seq,
                    reply: Some(reply),
                    sent_at: Instant::now(),
                },
            );
        }
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

/// `clear_video`: drop queued outgoing video.
pub(super) async fn clear_video(
    ctx: CommandContext<'_>,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_ref() else {
        let _ = reply.send(Err(anyhow!("no active owned call")));
        return;
    };
    if !ctx.control.supports_synthetic_media() {
        let _ = reply.send(Err(anyhow!(
            "daemon speaks call protocol v{}; call.clear_video requires v4 or newer",
            ctx.control.protocol_version
        )));
        return;
    }
    let rid = request_id();
    match send_json(
        &mut ctx.control.socket,
        &CallCommand::ClearVideo {
            request_id: rid.clone(),
            call_id: call.call_id.clone(),
        },
    )
    .await
    {
        Ok(()) => {
            ctx.pending.insert(
                rid,
                PendingRequest {
                    kind: PendingKind::ClearVideo,
                    event_seq_before: before_seq,
                    reply: Some(reply),
                    sent_at: Instant::now(),
                },
            );
        }
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

/// `audio`: switch the audio source.
pub(super) async fn set_audio_source(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let raw = match request.get("source").and_then(Value::as_str) {
        Some(s) => s,
        None => {
            let _ = reply.send(Err(anyhow!("audio source is required")));
            return;
        }
    };
    match AudioSourceSpec::parse(raw) {
        Ok(spec) => match ctx.audio_io.set_input(spec, ctx.audio_format).await {
            Ok(()) => {
                let label = ctx.audio_io.input_spec().label();
                let _ = reply.send(Ok(json!({
                    "audioSource": label,
                    "eventSeq": before_seq,
                })));
            }
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        },
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

/// `video`: switch the video source, restarting capture in the owned call.
pub(super) async fn set_video_source(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let raw = match request.get("source").and_then(Value::as_str) {
        Some(s) => s,
        None => {
            let _ = reply.send(Err(anyhow!("video source is required")));
            return;
        }
    };
    match CameraSource::parse(raw) {
        Ok(spec) => {
            if let Some(call) = ctx.active_call.as_mut() {
                if spec.is_off() {
                    *ctx.current_video_source = spec;
                    call.video_capture.take();
                    if call.camera_enabled && call.video_allowed {
                        let old_enabled = call.camera_enabled;
                        call.camera_enabled = false;
                        let rid = request_id();
                        if send_json(
                            &mut ctx.control.socket,
                            &CallCommand::Camera {
                                request_id: rid.clone(),
                                call_id: call.call_id.clone(),
                                enabled: false,
                            },
                        )
                        .await
                        .is_ok()
                        {
                            ctx.pending.insert(
                                rid,
                                PendingRequest {
                                    kind: PendingKind::Camera {
                                        old_enabled,
                                        new_enabled: false,
                                    },
                                    event_seq_before: before_seq,
                                    reply: None,
                                    sent_at: Instant::now(),
                                },
                            );
                        }
                    }
                } else if call.camera_enabled && call.video_allowed {
                    if let Some(format) = call
                        .media
                        .as_ref()
                        .and_then(|m| m.video_send_track.as_ref())
                        .and_then(CallTrack::video_format)
                    {
                        let src = spec.clone();
                        let started = match tokio::task::spawn_blocking(move || {
                            LocalVideoCapture::start(&src, format)
                        })
                        .await
                        {
                            Ok(Ok(cap)) => cap,
                            Ok(Err(err)) => {
                                let _ = reply.send(Err(err));
                                return;
                            }
                            Err(err) => {
                                let _ = reply.send(Err(anyhow!("camera worker panicked: {err}")));
                                return;
                            }
                        };
                        // Replace capture and source only after the new source starts cleanly.
                        call.video_capture = Some(started);
                        *ctx.current_video_source = spec;
                        ctx.bus.emit(json!({
                            "type": "media.video_capture_started",
                            "callId": call.call_id,
                            "source": ctx.current_video_source.label(),
                            "codec": format.codec,
                        }));
                    } else {
                        *ctx.current_video_source = spec;
                    }
                } else {
                    *ctx.current_video_source = spec;
                }
            } else {
                *ctx.current_video_source = spec;
            }
            let _ = reply.send(Ok(json!({
                "videoSource": ctx.current_video_source.label(),
                "eventSeq": before_seq,
            })));
        }
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

/// `keyframe`: ask the remote side for keyframes.
pub(super) async fn request_keyframes(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_mut() else {
        let _ = reply.send(Err(anyhow!("no active owned call")));
        return;
    };
    let Some(media) = call.media.as_mut() else {
        let _ = reply.send(Err(anyhow!("media socket is not attached yet")));
        return;
    };
    let track_ids: Vec<u32> = match request.get("track").and_then(Value::as_u64) {
        Some(id) => vec![id as u32],
        None => {
            let ids = call.inspector.video_receive_track_ids();
            if ids.is_empty() {
                media.receive_video.tracks().keys().copied().collect()
            } else {
                ids
            }
        }
    };
    if track_ids.is_empty() {
        let _ = reply.send(Err(anyhow!("no active remote video tracks")));
        return;
    }
    for id in &track_ids {
        if let Err(err) = media.request_keyframe(*id).await {
            let _ = reply.send(Err(err));
            return;
        }
    }
    let _ = reply.send(Ok(json!({
        "callId": call.call_id,
        "tracks": track_ids,
        "eventSeq": before_seq,
    })));
}

/// `snapshot`: save snapshots of received video.
pub(super) fn take_snapshots(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_mut() else {
        let _ = reply.send(Err(anyhow!("no active owned call")));
        return;
    };
    let track = request
        .get("track")
        .and_then(Value::as_u64)
        .map(|v| v as u32);
    let out_arg = request
        .get("out")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let (out_path, is_file) = match out_arg {
        Some(p) => {
            let looks_like_file = p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                ext.eq_ignore_ascii_case("jpg")
                    || ext.eq_ignore_ascii_case("jpeg")
                    || ext.eq_ignore_ascii_case("png")
            });
            (p, looks_like_file)
        }
        None => (ctx.session_dir.join("snapshots"), false),
    };
    match call.inspector.save_snapshots(track, &out_path, is_file) {
        Ok(snaps) => {
            for snap in &snaps {
                ctx.bus.emit(json!({
                    "type": "media.snapshot",
                    "callId": call.call_id,
                    "snapshot": snap,
                }));
            }
            let _ = reply.send(Ok(json!({
                "callId": call.call_id,
                "snapshots": snaps,
                "eventSeq": before_seq,
            })));
        }
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

/// `record.start`: start recording the owned call.
pub(super) async fn start_recording(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    let Some(call) = ctx.active_call.as_mut() else {
        let _ = reply.send(Err(anyhow!("no active owned call to record")));
        return;
    };
    let dir = request
        .get("dir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            ctx.rec_jobs
                .next_auto_dir(&ctx.session_dir.join("recordings"), &call.call_id)
        });
    if call.inspector.active_recording_dir() == Some(dir.as_path()) || ctx.rec_jobs.dir_in_use(&dir)
    {
        let _ = reply.send(Err(anyhow!(
            "recording directory {} is already in use; choose a new directory or wait for the active recording to finish",
            dir.display()
        )));
        return;
    }
    // Start the new recorder first so a bad directory leaves any active recording intact,
    // then detach any previous active recorder (including `--record-dir`) to finalize on a
    // background blocking task so FFmpeg encoding never stalls the session actor loop.
    match CallRecorder::start(dir, call.inspector.sample_rate(), 1) {
        Ok(new_recorder) => {
            let (report, prev) = call.inspector.replace_recorder(new_recorder);
            if let Some(old_recorder) = prev {
                ctx.rec_jobs
                    .spawn(call.call_id.clone(), old_recorder, Vec::new(), Vec::new());
            }
            if let Some(media) = call.media.as_mut() {
                let mut track_ids = call.inspector.video_receive_track_ids();
                if track_ids.is_empty() {
                    track_ids = media.receive_video.tracks().keys().copied().collect();
                }
                for id in track_ids {
                    let _ = media.request_keyframe(id).await;
                }
            }
            ctx.bus.emit(json!({
                "type": "recording.started",
                "callId": call.call_id,
                "recording": report,
            }));
            let _ = reply.send(Ok(json!({
                "callId": call.call_id,
                "recording": report,
                "eventSeq": before_seq,
            })));
        }
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

/// `record.stop`: stop the active recording.
pub(super) fn stop_recording(
    ctx: CommandContext<'_>,
    reply: oneshot::Sender<Result<Value>>,
    before_seq: u64,
) {
    if let Some(call) = ctx.active_call.as_mut() {
        if let Some(recorder) = call.inspector.take_recorder() {
            ctx.rec_jobs.spawn(
                call.call_id.clone(),
                recorder,
                vec![(before_seq, reply)],
                Vec::new(),
            );
        } else if let Some(job) = ctx.rec_jobs.latest_for_call_mut(&call.call_id) {
            job.stop_waiters.push((before_seq, reply));
        } else {
            let _ = reply.send(Ok(json!({
                "callId": call.call_id,
                "recording": Value::Null,
                "eventSeq": before_seq,
            })));
        }
    } else if let Some(job) = ctx.rec_jobs.latest_any_mut() {
        job.stop_waiters.push((before_seq, reply));
    } else {
        let _ = reply.send(Ok(json!({
            "recording": ctx.last_recording,
            "eventSeq": before_seq,
        })));
    }
}
