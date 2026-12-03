//! Scoped conference media probes. PCM and packet contents are not retained.
//! Generated audio requires the separately enabled duplex-probe mode.
use super::*;
#[cfg(test)]
use wechat_calls::conference_media::ConferenceReceiver as Receiver;
#[cfg(test)]
use wechat_calls::native_media::reconcile_roster;
use wechat_calls::native_media::{
    run_conference_media_with_video, ConferenceMediaOptions,
    ConferenceMediaReport as ReceiveReport, ConferenceRoster as RosterSnapshot,
};
use wechat_protocol::calls::relay::SelectedRelay;

#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
pub(super) fn run(
    transport: &FencedTransport,
    state: &mut AccountState,
    authority: AppAuthority,
    session: &mut ConferenceSession,
    tasks: &mut Tasks,
    probe: ProbeMode,
    prefer_live98: bool,
    audio: std::sync::mpsc::Receiver<QueuedAudio>,
    video: std::sync::mpsc::Receiver<QueuedVideo>,
    keyframe_rx: std::sync::mpsc::Receiver<u32>,
) -> Result<()> {
    let core = transport.core.upgrade().context("Conference core closed")?;
    let (connection_index, udp_index) =
        super::super::media::select_relay_indices(&session.relay_candidates()?);
    let selected = session.take_media(connection_index, udp_index)?;
    let initial_profile = session.media_profile()?;
    let is_video = transport.worker.call_type == CallType::Video;
    let wire_codec = super::super::media::wire_codec_for_mask(session.video_dec_cap_mask());
    let multi_speaker = matches!(probe, ProbeMode::MultiReceive | ProbeMode::DuplexTone);
    let transmit_grouping = matches!(probe, ProbeMode::Application | ProbeMode::DuplexTone)
        .then_some((initial_profile[1] >> 8) as u8);
    let (application, recv_video_format) = if probe == ProbeMode::Application {
        let ControlAdmission::Owner(sink) = &transport.admission else {
            bail!("Conference application requires an owner")
        };
        if is_video {
            let _ = transport
                .runtime
                .block_on(sink.set_video_wire_codec(wire_codec));
        }
        let (send_fmt, recv_fmt) = if is_video {
            sink.negotiated_video_formats().unwrap_or((None, None))
        } else {
            (None, None)
        };
        (
            Some(Application {
                sink: sink.clone(),
                runtime: transport.runtime.clone(),
                audio,
                video: is_video.then_some(video),
                send_video_format: send_fmt,
                recv_video_format: recv_fmt,
                wire_codec,
            }),
            recv_fmt,
        )
    } else {
        (None, None)
    };
    let roster = Arc::new(Mutex::new(RosterSnapshot {
        revision: 0,
        members: session.members(),
    }));
    let (peer_kf_tx, peer_kf_rx) = std::sync::mpsc::sync_channel::<()>(4);
    let has_tx_video = application
        .as_ref()
        .is_some_and(|app| app.send_video_format.is_some() && app.video.is_some());
    let video_owner = application
        .as_ref()
        .map(|app| (app.sink.clone(), app.runtime.clone()));
    let video_bridge = Arc::new(super::super::media::VideoRxBridge::new(
        None,
        recv_video_format,
        keyframe_rx,
        transport.worker.video_keyframe_requests.clone(),
        has_tx_video.then_some(peer_kf_tx),
        None,
        None,
        prefer_live98,
        video_owner,
    ));
    let own_member = selected.own_member;
    let mut video_track_gens = BTreeMap::<u16, u32>::new();
    let mut announced_video = Vec::<u16>::new();
    if is_video {
        let initial_video = desired_conference_video_members(&session.members(), own_member);
        if !initial_video.is_empty() {
            announce_conference_video_tracks(
                transport,
                recv_video_format,
                &video_bridge,
                &initial_video,
                &mut announced_video,
                &mut video_track_gens,
            );
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let media_stop = stop.clone();
    let media_done = done.clone();
    let media_roster = roster.clone();
    let media_video_bridge = video_bridge.clone();
    let worker = transport.worker.clone();
    let thread = thread::Builder::new()
        .name("wechat-group-receive-probe".into())
        .spawn(move || {
            let report = observe(
                &worker,
                selected,
                &media_roster,
                &media_stop,
                &media_video_bridge,
                peer_kf_rx,
                ProbeOptions {
                    multi_speaker,
                    transmit_grouping,
                    video_enabled: is_video,
                    application,
                },
            );
            media_done.store(true, Ordering::Release);
            worker.media_stop.store(true, Ordering::Release);
            report
        })?;
    let control = (|| -> Result<()> {
        let mut last_invitation = unix_ms()?;
        let mut last_microphone = 0u64;
        let mut last_subscribe = 0u64;
        let mut subscribed_video = Vec::<u16>::new();
        let mut seen_remote_member = has_joined_remote_member(&session.members(), own_member);
        if transport.worker.muted.load(Ordering::Acquire) {
            let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros())?;
            last_microphone = last_microphone.saturating_add(1).max(now);
            let camera = transport.worker.camera_enabled.load(Ordering::Acquire);
            let _ = session.set_av(
                transport,
                state,
                authority,
                false,
                camera,
                last_microphone,
                tasks.next()?,
            );
        }
        let deadline = Instant::now()
            + Duration::from_secs(if probe == ProbeMode::Application {
                1200
            } else if multi_speaker {
                120
            } else {
                48
            });
        transport
            .worker
            .joined_commands_ready
            .store(true, Ordering::Release);
        while transport.worker.current()
            && !transport.worker.stop.load(Ordering::Acquire)
            && !done.load(Ordering::Acquire)
            && Instant::now() < deadline
        {
            loop {
                let command = transport
                    .worker
                    .conference_commands
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Conference command queue closed"))?
                    .pop_front();
                let Some(command) = command else { break };
                if command.reply.is_closed() {
                    continue;
                }
                let result = match command.action {
                    // The subscription follows below, before the next poll.
                    CommandAction::Watch => Ok(CommandResult::Watch),
                    CommandAction::Invite(contacts) => {
                        last_invitation = last_invitation
                            .checked_add(1)
                            .context("Conference invitation ID exhausted")?
                            .max(unix_ms()?);
                        session
                            .invite(
                                transport,
                                state,
                                authority,
                                &contacts,
                                last_invitation,
                                tasks.next()?,
                            )
                            .map(|response| {
                                CommandResult::Invitations(super::invitation_results(
                                    &contacts,
                                    &response.invite_results,
                                    response
                                        .verification_url
                                        .as_ref()
                                        .is_some_and(|url| !url.is_empty()),
                                ))
                            })
                    }
                    CommandAction::Mute => {
                        let now = u64::try_from(
                            SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros(),
                        )?;
                        last_microphone = last_microphone
                            .checked_add(1)
                            .context("Conference microphone clock exhausted")?
                            .max(now);
                        let mic = !transport.worker.muted.load(Ordering::Acquire);
                        let camera = transport.worker.camera_enabled.load(Ordering::Acquire);
                        session
                            .set_av(
                                transport,
                                state,
                                authority,
                                mic,
                                camera,
                                last_microphone,
                                tasks.next()?,
                            )
                            .map(|()| CommandResult::Muted)
                    }
                    CommandAction::Camera => {
                        let now = u64::try_from(
                            SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros(),
                        )?;
                        last_microphone = last_microphone
                            .checked_add(1)
                            .context("Conference AV clock exhausted")?
                            .max(now);
                        let mic = !transport.worker.muted.load(Ordering::Acquire);
                        let camera = transport.worker.camera_enabled.load(Ordering::Acquire);
                        session
                            .set_av(
                                transport,
                                state,
                                authority,
                                mic,
                                camera,
                                last_microphone,
                                tasks.next()?,
                            )
                            .map(|()| CommandResult::Camera)
                    }
                };
                let result = result.map_err(|error| {
                    if error.is::<CallRpcNotSubmitted>() {
                        service_error(CallErrorCode::Stale)
                    } else {
                        service_error(CallErrorCode::OutcomeUnknown)
                    }
                });
                let _ = command.reply.send(result);
            }
            publish_roster(transport, session, &roster)?;
            let members = session.members();
            if has_joined_remote_member(&members, own_member) {
                seen_remote_member = true;
            } else if should_exit_after_remote_departure(seen_remote_member, &members, own_member) {
                break;
            }
            if is_video
                && transport.worker.current()
                && !done.load(Ordering::Acquire)
                && !transport.worker.stop.load(Ordering::Acquire)
            {
                sync_conference_video_subscriptions(
                    transport,
                    state,
                    authority,
                    session,
                    tasks,
                    own_member,
                    recv_video_format,
                    &video_bridge,
                    &mut subscribed_video,
                    &mut announced_video,
                    &mut video_track_gens,
                    &mut last_subscribe,
                )?;
            }
            match session.poll(transport, state, authority, tasks.next()?) {
                Ok(true) => {}
                Ok(false) => bail!("Conference membership ended"),
                Err(error)
                    if error.is::<CallLiveSyncInterrupted>() && transport.worker.has_commands() =>
                {
                    continue
                }
                Err(error)
                    if error.is::<CallLiveSyncInterrupted>()
                        && (done.load(Ordering::Acquire)
                            || transport.worker.stop.load(Ordering::Acquire)
                            || transport.worker.media_stop.load(Ordering::Acquire)) =>
                {
                    break
                }
                Err(error) => return Err(error),
            }
            let (connection_index, udp_index) =
                super::super::media::select_relay_indices(&session.relay_candidates()?);
            session.take_media(connection_index, udp_index)?;
            if transmit_grouping.is_some() {
                ensure!(
                    same_media_format(initial_profile, session.media_profile()?),
                    "Conference transmit profile changed"
                );
            }
            publish_roster(transport, session, &roster)?;
            let members = session.members();
            if has_joined_remote_member(&members, own_member) {
                seen_remote_member = true;
            } else if should_exit_after_remote_departure(seen_remote_member, &members, own_member) {
                break;
            }
            if is_video
                && transport.worker.current()
                && !done.load(Ordering::Acquire)
                && !transport.worker.stop.load(Ordering::Acquire)
            {
                sync_conference_video_subscriptions(
                    transport,
                    state,
                    authority,
                    session,
                    tasks,
                    own_member,
                    recv_video_format,
                    &video_bridge,
                    &mut subscribed_video,
                    &mut announced_video,
                    &mut video_track_gens,
                    &mut last_subscribe,
                )?;
            }
        }
        Ok(())
    })();
    if let ControlAdmission::Owner(sink) = &transport.admission {
        let _ = transport.runtime.block_on(sink.ending());
    }
    stop.store(true, Ordering::Release);
    transport.worker.media_stop.store(true, Ordering::Release);
    let mut report = thread
        .join()
        .map_err(|_| anyhow::anyhow!("Conference receive worker failed"))?;
    video_bridge.shutdown();
    report.ignored_controls = session.ignored_control_count();
    report.control_stopped = control.is_err();
    report.control_failure = control.as_ref().err().map(|error| {
        error
            .downcast_ref::<wechat_protocol::calls::host_transport::CallHostRpcError>()
            .map_or("conference_control_failed", |error| error.code)
    });
    core.store.put_runtime(
        &transport.account,
        &format!("call-conference-receive:{}", transport.call_id),
        &serde_json::to_vec(&report)?,
    )?;
    Ok(())
}

// Both profiles must pass session.take_media first. Extended capability flags,
// P2P lite-access channel bit (2 <-> 3), and channel health policy (0 <-> 3)
// can update as participants join without changing the running codec or packet grouping.
fn same_media_format(initial: [u64; 6], current: [u64; 6]) -> bool {
    initial[..2] == current[..2]
}

fn publish_roster(
    transport: &FencedTransport,
    session: &ConferenceSession,
    roster: &Mutex<RosterSnapshot>,
) -> Result<()> {
    let members = session.members();
    let changed = {
        let mut current = roster
            .lock()
            .map_err(|_| anyhow::anyhow!("Conference roster unavailable"))?;
        if members != current.members {
            current.revision = current
                .revision
                .checked_add(1)
                .context("Conference roster revision exhausted")?;
            current.members = members.clone();
            true
        } else {
            false
        }
    };
    if changed {
        if let ControlAdmission::Owner(sink) = &transport.admission {
            transport
                .runtime
                .block_on(sink.participants(members.into_iter().map(participant).collect()))?;
        }
    }
    Ok(())
}

fn has_joined_remote_member(
    members: &[wechat_calls::session::ConferenceMember],
    own_member: u16,
) -> bool {
    members
        .iter()
        .any(|member| member.status == 1 && member.member_id != own_member)
}

fn has_pending_remote_member(
    members: &[wechat_calls::session::ConferenceMember],
    own_member: u16,
) -> bool {
    members
        .iter()
        .any(|member| matches!(member.status, 2 | 3) && member.member_id != own_member)
}

fn should_exit_after_remote_departure(
    seen_remote_member: bool,
    members: &[wechat_calls::session::ConferenceMember],
    own_member: u16,
) -> bool {
    seen_remote_member
        && !has_joined_remote_member(members, own_member)
        && !has_pending_remote_member(members, own_member)
}

fn desired_conference_video_members(
    members: &[wechat_calls::session::ConferenceMember],
    own_member: u16,
) -> Vec<u16> {
    let mut desired: Vec<u16> = members
        .iter()
        .filter(|member| {
            member.member_id != own_member
                && member.status == 1
                && member.camera_enabled == Some(true)
        })
        .map(|member| member.member_id)
        .collect();
    desired.sort_unstable();
    desired.dedup();
    desired.truncate(9);
    desired
}

/// The members of `members` whose receive video track is watched.
fn watched_conference_members(members: &[u16], watches: impl Fn(u32) -> bool) -> Vec<u16> {
    members
        .iter()
        .copied()
        .filter(|&member| watches(crate::call_types::VIDEO_RECEIVE_TRACK_BASE + u32::from(member)))
        .collect()
}

fn announce_conference_video_tracks(
    transport: &FencedTransport,
    recv_video_format: Option<crate::call_types::CallVideoFormat>,
    video_bridge: &super::super::media::VideoRxBridge,
    desired: &[u16],
    announced_video: &mut Vec<u16>,
    video_track_gens: &mut BTreeMap<u16, u32>,
) {
    if desired == announced_video.as_slice() {
        return;
    }
    for &member in desired {
        if !announced_video.contains(&member) {
            let entry = video_track_gens.entry(member).or_insert(0);
            *entry = entry.saturating_add(1);
        }
    }
    announced_video.clear();
    announced_video.extend_from_slice(desired);
    let active: Vec<(u16, u32)> = announced_video
        .iter()
        .map(|&member| (member, *video_track_gens.get(&member).unwrap_or(&1)))
        .collect();
    if let (Some(format), ControlAdmission::Owner(sink)) = (recv_video_format, &transport.admission)
    {
        let tracks = active
            .iter()
            .map(
                |&(member, generation)| crate::call_types::CallTrack::Video {
                    id: crate::call_types::VIDEO_RECEIVE_TRACK_BASE + u32::from(member),
                    generation,
                    direction: crate::call_types::CallTrackDirection::Receive,
                    format,
                    participant_id: Some(format!("member-{member}")),
                    active: true,
                },
            )
            .collect();
        let _ = transport
            .runtime
            .block_on(sink.receive_video_tracks(tracks));
    }
    video_bridge.set_conference_tracks(&active);
}

#[allow(clippy::too_many_arguments)]
fn sync_conference_video_subscriptions(
    transport: &FencedTransport,
    state: &mut AccountState,
    authority: AppAuthority,
    session: &mut ConferenceSession,
    tasks: &mut Tasks,
    own_member: u16,
    recv_video_format: Option<crate::call_types::CallVideoFormat>,
    video_bridge: &super::super::media::VideoRxBridge,
    subscribed_video: &mut Vec<u16>,
    announced_video: &mut Vec<u16>,
    video_track_gens: &mut BTreeMap<u16, u32>,
    last_subscribe: &mut u64,
) -> Result<()> {
    let desired = desired_conference_video_members(&session.members(), own_member);
    // A member nobody watches keeps its track, but isn't subscribed to.
    let wanted = watched_conference_members(&desired, |track_id| {
        transport.worker.watches_track(track_id)
    });
    if wanted == *subscribed_video {
        announce_conference_video_tracks(
            transport,
            recv_video_format,
            video_bridge,
            &desired,
            announced_video,
            video_track_gens,
        );
        return Ok(());
    }
    let targets: Vec<(u32, u32)> = wanted.iter().map(|&id| (u32::from(id), 640)).collect();
    // Best-effort subscribe with one quick bounded retry so a transient RPC error
    // does not leave remote video unsubscribed for an entire LiveSync poll interval.
    let mut subscribed_ok = false;
    for attempt in 0..2 {
        if !transport.worker.current() || transport.worker.stop.load(Ordering::Acquire) {
            break;
        }
        let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros())?;
        *last_subscribe = last_subscribe
            .checked_add(1)
            .context("Conference subscribe clock exhausted")?
            .max(now);
        match session.subscribe_video(
            transport,
            state,
            authority,
            &targets,
            *last_subscribe,
            tasks.next()?,
        ) {
            Ok(()) => {
                subscribed_ok = true;
                break;
            }
            Err(error) => {
                if std::env::var("WX_CALL_VIDEO_TRACE").as_deref() == Ok("1") {
                    eprintln!(
                        "[wechat-call-video] conference subscribe attempt={} targets={:?} failed: {error:#}",
                        attempt + 1,
                        wanted
                    );
                }
                if !transport.worker.current() || transport.worker.stop.load(Ordering::Acquire) {
                    break;
                }
                if attempt == 0 {
                    thread::sleep(Duration::from_millis(250));
                }
            }
        }
    }
    if subscribed_ok {
        if std::env::var("WX_CALL_VIDEO_TRACE").as_deref() == Ok("1") {
            eprintln!(
                "[wechat-call-video] conference subscribe ok targets={wanted:?} own={own_member}"
            );
        }
        *subscribed_video = wanted;
        announce_conference_video_tracks(
            transport,
            recv_video_format,
            video_bridge,
            &desired,
            announced_video,
            video_track_gens,
        );
    }
    Ok(())
}

struct Application {
    sink: BackendSink,
    runtime: tokio::runtime::Handle,
    audio: std::sync::mpsc::Receiver<QueuedAudio>,
    video: Option<std::sync::mpsc::Receiver<QueuedVideo>>,
    send_video_format: Option<crate::call_types::CallVideoFormat>,
    #[allow(dead_code)]
    recv_video_format: Option<crate::call_types::CallVideoFormat>,
    wire_codec: crate::call_types::CallVideoCodec,
}
struct ProbeOptions {
    multi_speaker: bool,
    transmit_grouping: Option<u8>,
    video_enabled: bool,
    application: Option<Application>,
}
fn observe(
    worker: &Arc<Worker>,
    selected: SelectedRelay,
    roster: &Mutex<RosterSnapshot>,
    stop: &AtomicBool,
    video_bridge: &super::super::media::VideoRxBridge,
    peer_kf_rx: std::sync::mpsc::Receiver<()>,
    options: ProbeOptions,
) -> ReceiveReport {
    let (application, audio, tx_bridge) = if let Some(app) = options.application {
        let tx_bridge = match (app.send_video_format, app.video) {
            (Some(fmt), Some(rx)) => super::super::media::spawn_video_tx_bridge(
                worker.clone(),
                fmt,
                app.wire_codec,
                rx,
                peer_kf_rx,
                app.sink.clone(),
                app.runtime.clone(),
            )
            .ok(),
            _ => None,
        };
        (Some((app.sink, app.runtime)), Some(app.audio), tx_bridge)
    } else {
        (None, None, None)
    };
    let (direct_video_rx, tx_handle) = match tx_bridge {
        Some((rx, handle)) => (Some(rx), Some(handle)),
        None => (None, None),
    };
    let host = super::super::media::Host {
        worker,
        owner: application.as_ref().map(|(sink, runtime)| (sink, runtime)),
        video: Some(video_bridge),
    };
    let options = ConferenceMediaOptions {
        epoch: MediaEpoch {
            account_generation: nonzero64(worker.lease.authority().generation.as_bytes()),
            logout_epoch: 0,
            call_generation: nonzero64(worker.identity.call_id().as_bytes()),
            key_generation: 1,
        },
        multi_speaker: options.multi_speaker,
        transmit_grouping: options.transmit_grouping,
        video_enabled: options.video_enabled,
    };
    let report = run_conference_media_with_video(
        &host,
        selected,
        roster,
        stop,
        options,
        audio,
        direct_video_rx,
    );
    // Signal worker.media_stop before joining wechat-video-tx so remote-end/all-remotes-left
    // exits never deadlock waiting for Worker.video to disconnect.
    worker.media_stop.store(true, Ordering::Release);
    if let Some(handle) = tx_handle {
        let _ = handle.join();
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_calls::session::ConferenceMember;

    #[test]
    fn only_watched_members_are_subscribed_to() {
        use crate::call_types::VIDEO_RECEIVE_TRACK_BASE as BASE;
        let wanted = |watch: &crate::calls::service::VideoWatch, members: &[u16]| {
            watched_conference_members(members, |track| watch.watches(track))
        };
        let mut watch = crate::calls::service::VideoWatch::default();
        assert_eq!(wanted(&watch, &[2, 3]), [2, 3]);
        watch.set(Some(BASE + 3), false);
        assert_eq!(wanted(&watch, &[2, 3]), [2]);
        // Off for all: nobody who joins later is subscribed to either.
        watch.set(None, false);
        assert!(wanted(&watch, &[2, 3, 4]).is_empty());
        watch.set(Some(BASE + 4), true);
        assert_eq!(wanted(&watch, &[2, 3, 4]), [4]);
    }

    #[test]
    fn explicit_exit_is_a_departure_without_confusing_invitation_or_microphone_state() {
        use crate::call_types::CallMembership;
        let mut remote = member(3, "remote");
        remote.microphone_enabled = Some(false);
        assert_eq!(
            participant(remote.clone()).membership,
            CallMembership::Joined
        );
        assert_eq!(participant(remote.clone()).microphone_enabled, Some(false));
        remote.status = 4;
        let departed = participant(remote.clone());
        assert_eq!(departed.membership, CallMembership::Left);
        assert_eq!(departed.microphone_enabled, None);
        assert_eq!(departed.participant_id, "member-3");
        assert_eq!(departed.contact_id, "remote");
        use crate::call_types::CallParticipantStatusKind as Kind;
        for (code, kind) in [
            (0, Kind::Undefined),
            (1, Kind::Joined),
            (2, Kind::Invited),
            (3, Kind::Acknowledged),
            (4, Kind::Left),
            (5, Kind::Cancelled),
            (6, Kind::Busy),
            (7, Kind::Rejected),
            (8, Kind::NoResponse),
            (9, Kind::Unknown),
            (10, Kind::Unknown),
            (u32::MAX, Kind::Unknown),
        ] {
            remote.status = code;
            let observed = participant(remote.clone());
            assert_eq!(observed.status.unwrap().code, code);
            assert_eq!(observed.status.unwrap().kind, kind);
            if code == 2 || code == 3 {
                assert_eq!(observed.membership, CallMembership::Invited);
            }
        }
        remote.status = 1;
        assert_eq!(
            participant(remote.clone()).membership,
            CallMembership::Joined
        );
        for status in [0, 5, 6, 7, 8, 9, 10, u32::MAX] {
            remote.status = status;
            assert_eq!(
                participant(remote.clone()).membership,
                CallMembership::Unknown
            );
        }
    }

    #[test]
    fn admitted_channel_health_updates_preserve_the_running_media_format() {
        let creator = [17, 0x206, 0, 0, 2, 0];
        let joined = [17, 0x206, 0, 0, 2, 3];
        let joined_lite = [17, 0x206, 0x482_0000, 0, 3, 3];
        assert!(same_media_format(creator, joined));
        assert!(same_media_format(joined, creator));
        assert!(same_media_format(creator, joined_lite));
        assert!(same_media_format(joined_lite, creator));
        for index in 0..2 {
            let mut changed = creator;
            changed[index] ^= 1;
            assert!(!same_media_format(creator, changed));
        }
    }

    fn epoch() -> MediaEpoch {
        MediaEpoch {
            account_generation: 1,
            logout_epoch: 0,
            call_generation: 1,
            key_generation: 1,
        }
    }
    fn selected() -> SelectedRelay {
        SelectedRelay {
            room_id: 42,
            room_key: 77,
            own_member: 0,
            connection_id: 1,
            endpoint: "127.0.0.1:6000".parse().unwrap(),
            media_key: zeroize::Zeroizing::new([7; 32]),
            merge_mode: false,
        }
    }
    fn packet(member: u16) -> Vec<u8> {
        packet_at(member, 0)
    }
    fn packet_at(member: u16, sequence: u16) -> Vec<u8> {
        packet_with_metadata(member, sequence, 0)
    }
    fn packet_with_metadata(member: u16, sequence: u16, metadata: u8) -> Vec<u8> {
        let mut sender = Live96::new(
            [7; 32],
            77,
            MediaContext {
                room_id: 42,
                own_member: member,
                peer_member: if member == 0 { 1 } else { 0 },
                connection_id: 1,
            },
            epoch(),
        )
        .unwrap();
        sender
            .authorize_transmit(
                epoch(),
                TransmitScope::IsolatedCompatibilityTest {
                    intent_id: [8; 32],
                    deadline_ms: 1000,
                    allow_known_audio_overlap: false,
                },
            )
            .unwrap();
        let mut encoder =
            OpusEncoder::new(AudioFormat::new(16000, 1, 20).unwrap(), 20_000).unwrap();
        let encoded = encoder.encode(&[1000; 320]).unwrap();
        let mut packet = Vec::new();
        for index in 0..=sequence {
            packet = sender
                .seal_audio(
                    epoch(),
                    1,
                    &audio_packet::ordinary95_single(
                        metadata,
                        index,
                        u32::from(index) * 320,
                        &encoded,
                    )
                    .unwrap(),
                )
                .unwrap();
        }
        packet
    }
    #[test]
    fn authenticated_nonce_reuse_keeps_conference_audio_running_after_mute() {
        let mut receiver = Receiver::new(&selected(), 1, epoch()).unwrap();
        let mut bad = packet(1);
        *bad.last_mut().unwrap() ^= 1;
        receiver.consume(epoch(), &bad, 0, false).unwrap();
        assert_eq!(
            receiver.report.invalid_reasons.get("authentication"),
            Some(&1)
        );
        assert_eq!(receiver.report.invalid_while_inactive, 1);
        receiver.consume(epoch(), &packet(1), 0, true).unwrap();
        receiver
            .consume(epoch(), &packet_with_metadata(1, 0, 9), 0, false)
            .unwrap();
        receiver
            .consume(epoch(), &packet_with_metadata(1, 0, 9), 0, false)
            .unwrap();
        receiver
            .consume(epoch(), &packet_at(1, 1), 20, true)
            .unwrap();
        assert_eq!(
            receiver.report.authenticated_nonce_reuses.get(&0x10),
            Some(&1)
        );
        assert!(!receiver
            .report
            .invalid_reasons
            .contains_key("same_sender_nonce_conflict"));
        assert!(!receiver
            .report
            .invalid_reasons
            .contains_key("closed_or_stale"));
        assert_eq!(receiver.report.replayed_packets, 1);
        assert_eq!(receiver.report.decoded_frames, 2);
    }
    fn member(id: u16, name: &str) -> ConferenceMember {
        ConferenceMember {
            member_id: id,
            username: name.into(),
            status: 1,
            microphone_enabled: None,
            camera_enabled: None,
        }
    }
    #[test]
    fn microphone_mute_keeps_membership_and_authenticates_without_decoding() {
        let mut receivers = BTreeMap::new();
        let mut unbound = BTreeMap::new();
        let mut remote = member(1, "one");
        remote.microphone_enabled = Some(true);
        reconcile_roster(
            &selected(),
            epoch(),
            &[remote.clone()],
            &mut receivers,
            &mut unbound,
        )
        .unwrap();
        remote.microphone_enabled = Some(false);
        reconcile_roster(
            &selected(),
            epoch(),
            &[remote.clone()],
            &mut receivers,
            &mut unbound,
        )
        .unwrap();
        let bound = receivers.get_mut(&1).unwrap();
        assert!(bound.active);
        bound
            .receiver
            .consume(
                epoch(),
                &packet(1),
                0,
                bound.active && bound.microphone_enabled != Some(false),
            )
            .unwrap();
        assert_eq!(bound.receiver.report.authenticated_packets, 1);
        assert_eq!(bound.receiver.report.decoded_frames, 0);
        assert_eq!(bound.receiver.report.left_events, 0);
        remote.microphone_enabled = Some(true);
        reconcile_roster(
            &selected(),
            epoch(),
            &[remote],
            &mut receivers,
            &mut unbound,
        )
        .unwrap();
        let bound = receivers.get_mut(&1).unwrap();
        bound
            .receiver
            .consume(
                epoch(),
                &packet(1),
                20,
                bound.active && bound.microphone_enabled != Some(false),
            )
            .unwrap();
        bound
            .receiver
            .consume(
                epoch(),
                &packet_at(1, 1),
                40,
                bound.active && bound.microphone_enabled != Some(false),
            )
            .unwrap();
        assert_eq!(bound.receiver.report.replayed_packets, 1);
        assert_eq!(bound.receiver.report.decoded_frames, 1);
        assert_eq!(bound.receiver.report.joined_events, 1);
    }
    #[test]
    fn roster_join_leave_and_rejoin_preserve_other_sources_and_replay_history() {
        let mut receivers = BTreeMap::new();
        let mut unbound = BTreeMap::new();
        reconcile_roster(
            &selected(),
            epoch(),
            &[member(1, "one")],
            &mut receivers,
            &mut unbound,
        )
        .unwrap();
        receivers
            .get_mut(&1)
            .unwrap()
            .receiver
            .consume(epoch(), &packet(1), 0, true)
            .unwrap();
        reconcile_roster(
            &selected(),
            epoch(),
            &[member(1, "one"), member(2, "two")],
            &mut receivers,
            &mut unbound,
        )
        .unwrap();
        receivers
            .get_mut(&2)
            .unwrap()
            .receiver
            .consume(epoch(), &packet(2), 0, true)
            .unwrap();
        reconcile_roster(
            &selected(),
            epoch(),
            &[member(2, "two")],
            &mut receivers,
            &mut unbound,
        )
        .unwrap();
        assert!(!receivers[&1].active);
        assert!(receivers[&2].active);
        receivers
            .get_mut(&2)
            .unwrap()
            .receiver
            .consume(epoch(), &packet_at(2, 1), 1000, true)
            .unwrap();
        assert_eq!(receivers[&2].receiver.report.decoded_frames, 2);
        reconcile_roster(
            &selected(),
            epoch(),
            &[member(1, "one"), member(2, "two")],
            &mut receivers,
            &mut unbound,
        )
        .unwrap();
        let first = receivers.get_mut(&1).unwrap();
        first
            .receiver
            .consume(epoch(), &packet(1), 1000, first.active)
            .unwrap();
        assert_eq!(first.receiver.report.decoded_frames, 1);
        assert_eq!(first.receiver.report.replayed_packets, 1);
        assert_eq!(first.receiver.report.joined_events, 2);
        assert_eq!(first.receiver.report.left_events, 1);
        reconcile_roster(
            &selected(),
            epoch(),
            &[member(1, "different-person"), member(2, "two")],
            &mut receivers,
            &mut unbound,
        )
        .unwrap();
        assert!(!receivers[&1].active);
        assert!(receivers[&1].receiver.report.identity_quarantined);
        assert!(receivers[&2].active);
    }
    #[test]
    fn unbound_packets_never_decode_and_admission_does_not_reset_their_replay_ledger() {
        let mut receivers = BTreeMap::new();
        let mut unbound = BTreeMap::new();
        let mut candidate = Receiver::new(&selected(), 2, epoch()).unwrap();
        candidate.consume(epoch(), &packet(2), 0, false).unwrap();
        assert_eq!(candidate.report.authenticated_packets, 1);
        assert_eq!(candidate.report.decoded_frames, 0);
        unbound.insert(2, candidate);
        reconcile_roster(
            &selected(),
            epoch(),
            &[member(2, "two")],
            &mut receivers,
            &mut unbound,
        )
        .unwrap();
        let bound = receivers.get_mut(&2).unwrap();
        bound
            .receiver
            .consume(epoch(), &packet(2), 1000, bound.active)
            .unwrap();
        assert_eq!(bound.receiver.report.replayed_packets, 1);
        assert_eq!(bound.receiver.report.decoded_frames, 0);
        bound
            .receiver
            .consume(epoch(), &packet_at(2, 1), 1000, bound.active)
            .unwrap();
        assert_eq!(bound.receiver.report.decoded_frames, 1);
    }
    #[test]
    fn relayed_self_header_can_be_classified_without_claiming_remote_audio() {
        let mut self_receiver = Receiver::new(&selected(), 0, epoch()).unwrap();
        self_receiver
            .consume(epoch(), &packet(0), 0, false)
            .unwrap();
        assert_eq!(self_receiver.report.authenticated_packets, 1);
        assert_eq!(self_receiver.report.decoded_frames, 0);
    }
    #[test]
    fn independent_roster_receivers_accept_same_remote_sequence_and_keep_replay_state() {
        let mut first = Receiver::new(&selected(), 1, epoch()).unwrap();
        let mut second = Receiver::new(&selected(), 2, epoch()).unwrap();
        let one = packet(1);
        let two = packet(2);
        first.consume(epoch(), &one, 0, true).unwrap();
        second.consume(epoch(), &two, 0, true).unwrap();
        assert_eq!(first.report.decoded_frames, 1);
        assert_eq!(second.report.decoded_frames, 1);
        first.consume(epoch(), &one, 0, true).unwrap();
        assert_eq!(first.report.replayed_packets, 1);
        assert_eq!(second.report.replayed_packets, 0);
    }
    #[test]
    fn wrong_clear_or_protected_sender_does_not_reach_a_decoder() {
        let mut receiver = Receiver::new(&selected(), 1, epoch()).unwrap();
        receiver.consume(epoch(), &packet(2), 0, true).unwrap();
        let mut changed = packet(2);
        changed[10..12].copy_from_slice(&1u16.to_le_bytes());
        receiver.consume(epoch(), &changed, 0, true).unwrap();
        assert_eq!(receiver.report.decoded_frames, 0);
        assert_eq!(receiver.report.invalid_packets, 2);
    }

    #[test]
    fn has_joined_remote_member_detects_when_all_remotes_leave() {
        let mut own = member(0, "self");
        let mut remote = member(1, "peer");
        let mut invitee = member(2, "invitee");
        assert!(has_joined_remote_member(&[own.clone(), remote.clone()], 0));
        assert!(!should_exit_after_remote_departure(
            true,
            &[own.clone(), remote.clone()],
            0
        ));

        // Remote leaves (status = 4) while another invitee is still ringing (status = 2):
        // keep polling so the invitee can still join.
        remote.status = 4;
        invitee.status = 2;
        assert!(!has_joined_remote_member(
            &[own.clone(), remote.clone(), invitee.clone()],
            0
        ));
        assert!(has_pending_remote_member(
            &[own.clone(), remote.clone(), invitee.clone()],
            0
        ));
        assert!(!should_exit_after_remote_departure(
            true,
            &[own.clone(), remote.clone(), invitee.clone()],
            0
        ));

        // Invitee acknowledged (status = 3) also keeps the loop alive.
        invitee.status = 3;
        assert!(!should_exit_after_remote_departure(
            true,
            &[own.clone(), remote.clone(), invitee.clone()],
            0
        ));

        // Once all remote members have left/declined (status = 4), exit promptly.
        invitee.status = 4;
        assert!(should_exit_after_remote_departure(
            true,
            &[own.clone(), remote.clone(), invitee],
            0
        ));

        // Before any remote ever joined, do not exit early.
        assert!(!should_exit_after_remote_departure(
            false,
            &[own.clone(), remote],
            0
        ));

        // Own member alone does not count as a remote participant.
        own.status = 1;
        assert!(!has_joined_remote_member(&[own], 0));
    }
}
