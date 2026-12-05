//! How an interactive call starts: the participation a command asks for, the
//! monitor's keyboard handling, and the claim command `participate` sends.
use super::*;

/// The participation, audio devices and camera that a dial, answer or
/// conference command asks for, after checking the daemon can provide them.
pub(super) fn participation(
    control: &Control,
    command: CallsCommand,
) -> Result<(
    Participation,
    AudioOptions,
    super::super::video::CameraSource,
)> {
    match command {
        CallsCommand::Dial {
            contact,
            audio,
            media,
        } => {
            let prefs = ResolvedMediaPrefs::from_outgoing(&media)?;
            ensure!(
                control.capabilities.direct_audio,
                "direct calling unavailable on this daemon"
            );
            let call_type = if media.video {
                ensure!(
                    control.capabilities.direct_video,
                    "direct video calling unavailable on this daemon"
                );
                CallType::Video
            } else {
                CallType::Voice
            };
            if control.availability.busy {
                bail!("busy: the daemon already has an ongoing or unresolved call");
            }
            let camera_enabled = call_type == CallType::Video && !prefs.camera_off;
            Ok((
                Participation::Dial {
                    contact,
                    call_type,
                    camera_enabled,
                    muted: prefs.muted,
                },
                audio,
                prefs.camera_source,
            ))
        }
        CallsCommand::Answer {
            call_id,
            audio,
            media,
        } => {
            let prefs = ResolvedMediaPrefs::from_incoming(&media)?;
            let target = pin_answer(control, call_id.as_deref())?;
            let camera_enabled = target.call_type == CallType::Video
                && control.capabilities.direct_video
                && !prefs.camera_off;
            Ok((
                Participation::Answer {
                    target,
                    camera_enabled,
                    muted: prefs.muted,
                },
                audio,
                prefs.camera_source,
            ))
        }
        CallsCommand::Conference {
            command: Some(command),
        } => {
            if control.availability.busy {
                bail!("busy: the account already has an ongoing or unresolved call");
            }
            conference_participation(control, command)
        }
        CallsCommand::Monitor { .. } => unreachable!("run handles monitor"),
        CallsCommand::Conference { command: None }
        | CallsCommand::Session { .. }
        | CallsCommand::Status
        | CallsCommand::Devices => {
            unreachable!("status and sessions are handled without interactive devices")
        }
    }
}

fn conference_participation(
    control: &Control,
    command: ConferenceCommand,
) -> Result<(
    Participation,
    AudioOptions,
    super::super::video::CameraSource,
)> {
    Ok(match command {
        ConferenceCommand::Start {
            group,
            invitees,
            audio,
            media,
        } => {
            let prefs = ResolvedMediaPrefs::from_outgoing(&media)?;
            ensure!(
                control.capabilities.conference_create && control.capabilities.conference_audio,
                "conference creation/audio unavailable on this daemon"
            );
            let call_type = if media.video {
                ensure!(
                    control.capabilities.conference_video,
                    "conference video unavailable on this daemon"
                );
                CallType::Video
            } else {
                CallType::Voice
            };
            let camera_enabled = call_type == CallType::Video && !prefs.camera_off;
            (
                Participation::ConferenceStart {
                    group,
                    invitees,
                    call_type,
                    camera_enabled,
                    muted: prefs.muted,
                },
                audio,
                prefs.camera_source,
            )
        }
        ConferenceCommand::Join {
            group,
            audio,
            media,
        } => {
            let prefs = ResolvedMediaPrefs::from_outgoing(&media)?;
            ensure!(
                control.capabilities.conference_join && control.capabilities.conference_audio,
                "conference joining/audio unavailable on this daemon"
            );
            if media.video {
                ensure!(
                    control.capabilities.conference_video,
                    "conference video unavailable on this daemon"
                );
            }
            let invitation = conference_invitation(control, &group)?;
            let camera_enabled = media.video && !prefs.camera_off;
            (
                Participation::ConferenceJoin {
                    invitation,
                    camera_enabled,
                    muted: prefs.muted,
                },
                audio,
                prefs.camera_source,
            )
        }
    })
}

/// What the monitor reads and never changes.
pub(super) struct MonitorEnv<'a> {
    pub(super) remote: &'a Remote,
    pub(super) options: &'a AudioOptions,
    pub(super) prefs: &'a ResolvedMediaPrefs,
    pub(super) cancellation: &'a Cancellation,
}

/// What the monitor has shown and staged between events.
pub(super) struct MonitorState {
    pub(super) shown: Option<(String, u32)>,
    pub(super) dismissed: Option<(String, u32)>,
    pub(super) renew_after_terminal: bool,
    pub(super) shown_invitations: Vec<(String, u32)>,
    pub(super) staging: MonitorStaging,
}

/// Show new conference invitations and a new offer, with what is staged for them.
pub(super) fn show_monitor_prompts(
    control: &Control,
    prefs: &ResolvedMediaPrefs,
    state: &mut MonitorState,
) {
    let invitations = control
        .conference_invitations
        .iter()
        .map(|i| (i.invitation_id.clone(), i.revision))
        .collect::<Vec<_>>();
    if invitations != state.shown_invitations {
        state.shown_invitations = invitations;
        if !control.conference_invitations.is_empty() {
            state.staging.conference_muted = prefs.muted;
            state.staging.conference_camera = false;
            for (index, invitation) in control.conference_invitations.iter().enumerate() {
                eprintln!(
                    "Conference invitation {}: {} from {}.",
                    index + 1,
                    super::super::levels::clean_label(&invitation.group_id, 64),
                    super::super::levels::clean_label(&invitation.caller_id, 64),
                );
            }
            print_conference_staging(
                &state.staging,
                &prefs.camera_source,
                control.capabilities.conference_video,
            );
        }
    }
    if let Some(offer) = &control.offer {
        let identity = (offer.call_id.clone(), offer.revision);
        if state.shown.as_ref() != Some(&identity) && state.dismissed.as_ref() != Some(&identity) {
            state.staging.reset_for_offer(
                offer,
                prefs.muted,
                prefs.camera_off,
                control.capabilities.direct_video,
            );
            print_offer_prompt(
                offer,
                &state.staging,
                &prefs.camera_source,
                control.capabilities.direct_video,
            );
            state.shown = Some(identity);
        }
    }
}

/// One line typed at the monitor; `true` when the monitor should exit.
pub(super) async fn handle_monitor_line(
    env: &MonitorEnv<'_>,
    control: &mut Control,
    input: &mut Input,
    state: &mut MonitorState,
    line: &str,
) -> Result<bool> {
    let prefs = env.prefs;
    let trimmed = line.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "j" || lower.starts_with("j ") {
        return join_from_monitor(env, control, input, state, &lower).await;
    }
    if matches!(lower.as_str(), "m" | "mute") {
        if let Some(offer) = control.offer.as_ref() {
            state.staging.toggle_direct_mic();
            print_offer_prompt(
                offer,
                &state.staging,
                &prefs.camera_source,
                control.capabilities.direct_video,
            );
        } else if !control.conference_invitations.is_empty() {
            state.staging.toggle_conference_mic();
            print_conference_staging(
                &state.staging,
                &prefs.camera_source,
                control.capabilities.conference_video,
            );
        } else {
            eprintln!("No incoming call or conference invitation to stage.");
        }
        return Ok(false);
    }
    if matches!(lower.as_str(), "v" | "video" | "camera") {
        if let Some(offer) = control.offer.as_ref() {
            match state
                .staging
                .toggle_direct_camera(offer, control.capabilities.direct_video)
            {
                Ok(_) => print_offer_prompt(
                    offer,
                    &state.staging,
                    &prefs.camera_source,
                    control.capabilities.direct_video,
                ),
                Err(msg) => eprintln!("{msg}"),
            }
        } else if !control.conference_invitations.is_empty() {
            match state
                .staging
                .toggle_conference_camera(control.capabilities.conference_video)
            {
                Ok(_) => print_conference_staging(
                    &state.staging,
                    &prefs.camera_source,
                    control.capabilities.conference_video,
                ),
                Err(msg) => eprintln!("{msg}"),
            }
        } else {
            eprintln!("No incoming call or conference invitation to stage.");
        }
        return Ok(false);
    }
    let Some(offer) = control.offer.clone() else {
        return Ok(false);
    };
    match lower.as_str() {
        "a" | "accept" => return accept_from_monitor(env, control, input, state, offer).await,
        "d" | "dismiss" => {
            state.dismissed = Some((offer.call_id, offer.revision));
        }
        "r" | "reject" => {
            let result = control
                .command(CallCommand::Reject {
                    request_id: request_id(),
                    call_id: offer.call_id,
                    expected_revision: offer.revision,
                })
                .await;
            if let Err(error) = result {
                eprintln!("{error}");
            }
        }
        _ => eprintln!("Choose a, m, v, d or r; Ctrl-C exits."),
    }
    Ok(false)
}

async fn join_from_monitor(
    env: &MonitorEnv<'_>,
    control: &mut Control,
    input: &mut Input,
    state: &mut MonitorState,
    lower: &str,
) -> Result<bool> {
    let selected = lower
        .strip_prefix("j ")
        .unwrap_or("1")
        .parse::<usize>()
        .ok()
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| control.conference_invitations.get(index))
        .cloned();
    if let Some(invitation) = selected {
        if !control.capabilities.conference_join || !control.capabilities.conference_audio {
            eprintln!("Conference joining/audio unavailable.");
            return Ok(false);
        }
        if let Err(error) = participate(
            env.remote,
            control,
            env.options,
            Participation::ConferenceJoin {
                invitation,
                camera_enabled: state.staging.conference_camera
                    && control.capabilities.conference_video,
                muted: state.staging.conference_muted,
            },
            &env.prefs.camera_source,
            input,
            env.cancellation,
        )
        .await
        {
            eprintln!("{error}");
        }
        if env.cancellation.is_cancelled() {
            return Ok(true);
        }
        restore_monitor_readiness(control).await?;
        state.shown_invitations.clear();
        eprintln!("{MONITOR_WAITING}");
    } else {
        eprintln!("No matching current conference invitation.");
    }
    Ok(false)
}

async fn accept_from_monitor(
    env: &MonitorEnv<'_>,
    control: &mut Control,
    input: &mut Input,
    state: &mut MonitorState,
    offer: CallOffer,
) -> Result<bool> {
    state.renew_after_terminal = true;
    let camera_enabled = offer.call_type == CallType::Video
        && control.capabilities.direct_video
        && state.staging.direct_camera;
    let result = participate(
        env.remote,
        control,
        env.options,
        Participation::Answer {
            target: offer.into(),
            camera_enabled,
            muted: state.staging.direct_muted,
        },
        &env.prefs.camera_source,
        input,
        env.cancellation,
    )
    .await;
    let completed = result.is_ok();
    if let Err(error) = result {
        if env.cancellation.is_cancelled() {
            return Err(error);
        }
        eprintln!("{error}");
    }
    if env.cancellation.is_cancelled() {
        return Ok(true);
    }
    if completed || !control.availability.busy {
        restore_monitor_readiness(control).await?;
        state.renew_after_terminal = false;
    }
    state.shown = None;
    eprintln!("{MONITOR_WAITING}");
    Ok(false)
}

/// The readiness scope `participate` asks for before claiming the call.
pub(super) fn participation_scope(action: &Participation) -> CallReadyScope {
    match action {
        Participation::Dial { .. }
        | Participation::ConferenceStart { .. }
        | Participation::ConferenceJoin { .. } => CallReadyScope::Outgoing,
        Participation::Answer { target, .. } => CallReadyScope::Offer {
            call_id: target.call_id.clone(),
            expected_revision: target.revision,
        },
    }
}

/// The claim command for a participation and the call screen it opens. An
/// answer first waits for its exact offer.
pub(super) async fn claim_command(
    control: &mut Control,
    action: Participation,
    camera_source: &super::super::video::CameraSource,
    cancellation: &Cancellation,
) -> Result<(CallCommand, ActiveCallIntent)> {
    Ok(match action {
        Participation::Dial {
            contact,
            call_type,
            camera_enabled,
            muted,
        } => {
            let title = format!(
                "Direct {} Call • {}",
                if call_type == CallType::Video {
                    "Video"
                } else {
                    "Voice"
                },
                super::super::levels::clean_label(&contact, 48)
            );
            let intent = ActiveCallIntent {
                header_title: title,
                peer_label: contact.clone(),
                is_conference: false,
                video_allowed: call_type == CallType::Video && control.capabilities.direct_video,
                initial_camera: camera_enabled,
                initial_muted: muted,
                camera_source: camera_source.clone(),
            };
            let cmd = CallCommand::Dial {
                request_id: request_id(),
                target: CallTarget::Direct {
                    contact_id: contact,
                },
                call_type,
                camera_enabled: (call_type == CallType::Video).then_some(camera_enabled),
                muted: muted.then_some(true),
            };
            (cmd, intent)
        }
        Participation::ConferenceStart {
            group,
            invitees,
            call_type,
            camera_enabled,
            muted,
        } => {
            let title = format!(
                "Conference {} • {}",
                if call_type == CallType::Video {
                    "Video"
                } else {
                    "Voice"
                },
                super::super::levels::clean_label(&group, 48)
            );
            let intent = ActiveCallIntent {
                header_title: title,
                peer_label: group.clone(),
                is_conference: true,
                video_allowed: call_type == CallType::Video
                    && control.capabilities.conference_video,
                initial_camera: camera_enabled,
                initial_muted: muted,
                camera_source: camera_source.clone(),
            };
            let cmd = CallCommand::Dial {
                request_id: request_id(),
                target: CallTarget::Conference {
                    group_id: group,
                    invitees,
                },
                call_type,
                camera_enabled: (call_type == CallType::Video).then_some(camera_enabled),
                muted: muted.then_some(true),
            };
            (cmd, intent)
        }
        Participation::ConferenceJoin {
            invitation,
            camera_enabled,
            muted,
        } => {
            let title = format!(
                "Conference • {}",
                super::super::levels::clean_label(&invitation.group_id, 48)
            );
            let intent = ActiveCallIntent {
                header_title: title,
                peer_label: invitation.group_id.clone(),
                is_conference: true,
                video_allowed: control.capabilities.conference_video,
                initial_camera: camera_enabled,
                initial_muted: muted,
                camera_source: camera_source.clone(),
            };
            let cmd = CallCommand::Join {
                request_id: request_id(),
                invitation_id: invitation.invitation_id,
                invitation_revision: invitation.revision,
                camera_enabled: camera_enabled.then_some(true),
                muted: muted.then_some(true),
            };
            (cmd, intent)
        }
        Participation::Answer {
            target,
            camera_enabled,
            muted,
        } => {
            let offer = await_exact_offer(control, &target, cancellation).await?;
            let is_video = offer.call_type == CallType::Video;
            let title = format!(
                "Direct {} Call • {}",
                if is_video { "Video" } else { "Voice" },
                super::super::levels::clean_label(&offer.caller_id, 48)
            );
            let intent = ActiveCallIntent {
                header_title: title,
                peer_label: offer.caller_id.clone(),
                is_conference: false,
                video_allowed: is_video && control.capabilities.direct_video,
                initial_camera: is_video && camera_enabled,
                initial_muted: muted,
                camera_source: camera_source.clone(),
            };
            let cmd = CallCommand::Answer {
                request_id: request_id(),
                call_id: offer.call_id,
                expected_revision: offer.revision,
                camera_enabled: is_video.then_some(camera_enabled),
                muted: muted.then_some(true),
            };
            (cmd, intent)
        }
    })
}
