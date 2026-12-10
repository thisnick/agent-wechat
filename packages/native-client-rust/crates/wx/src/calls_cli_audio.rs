//! Interactive local audio and video devices. No device is opened until dial
//! or an accepted call, and cameras are only captured while enabled in a call.
use super::*;
use anyhow::{bail, ensure, Context};
use std::{io::IsTerminal, time::Instant};
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines, Stdin},
    time::timeout,
};
use tokio_tungstenite::tungstenite::Message;
use wechat_audio::AudioError;
use wechat_call_client::{audio::LocalAudio, media::MediaClient};
use wechat_calls::audio::AudioFormat;
use wechat_core::{
    call_types::{
        CallConferenceInvitation, CallReadyScope, CallState, CallTarget, CallTrack,
        CallTrackDirection, CallType,
    },
    calls::pcm_envelope::{MediaPayloadKind, WireMediaFrame},
};

#[path = "calls_cli_audio_call.rs"]
mod call_loop;
#[path = "calls_cli_audio_start.rs"]
mod start;

type Input = Lines<BufReader<Stdin>>;
const CALL_KEYS: &str = "m + Enter    Microphone          v + Enter    Camera\n\
                        s + Enter    Speaker             i + Enter    Invite (conference)\n\
                        p + Enter    Participants        d + Enter    Devices\n\
                        ? + Enter    Help                l/h + Enter  Leave / hangup\n\
                        Ctrl-C       Leave and exit";
const MONITOR_WAITING: &str =
    "Waiting for calls. Toggle m (mic) or v (camera) before accepting; Ctrl-C exits.";

#[derive(Clone, Debug)]
struct ResolvedMediaPrefs {
    camera_source: super::video::CameraSource,
    camera_off: bool,
    muted: bool,
}

impl ResolvedMediaPrefs {
    fn from_incoming(options: &IncomingMediaOptions) -> Result<Self> {
        let camera_source = match options.camera.as_deref() {
            Some(raw) => super::video::CameraSource::parse(raw)?,
            None => super::video::CameraSource::Auto,
        };
        Ok(Self {
            camera_off: options.camera_off || camera_source.is_off(),
            camera_source,
            muted: options.muted,
        })
    }

    fn from_outgoing(options: &OutgoingMediaOptions) -> Result<Self> {
        let camera_source = match options.camera.as_deref() {
            Some(raw) => super::video::CameraSource::parse(raw)?,
            None => super::video::CameraSource::Auto,
        };
        Ok(Self {
            camera_off: options.camera_off || camera_source.is_off(),
            camera_source,
            muted: options.muted,
        })
    }
}

/// Pre-answer media toggle state for interactive `wx calls monitor`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MonitorStaging {
    pub(super) direct_muted: bool,
    pub(super) direct_camera: bool,
    pub(super) conference_muted: bool,
    pub(super) conference_camera: bool,
    pub(super) camera_source_off: bool,
}

impl MonitorStaging {
    pub(super) fn new(default_muted: bool, default_camera_off: bool, source_off: bool) -> Self {
        Self {
            direct_muted: default_muted,
            direct_camera: !default_camera_off && !source_off,
            conference_muted: default_muted,
            conference_camera: false,
            camera_source_off: source_off,
        }
    }

    pub(super) fn reset_for_offer(
        &mut self,
        offer: &CallOffer,
        default_muted: bool,
        default_camera_off: bool,
        daemon_direct_video: bool,
    ) {
        self.direct_muted = default_muted;
        self.direct_camera = offer.call_type == CallType::Video
            && daemon_direct_video
            && !default_camera_off
            && !self.camera_source_off;
    }

    pub(super) fn toggle_direct_mic(&mut self) -> bool {
        self.direct_muted = !self.direct_muted;
        self.direct_muted
    }

    pub(super) fn toggle_direct_camera(
        &mut self,
        offer: &CallOffer,
        daemon_direct_video: bool,
    ) -> Result<bool, &'static str> {
        if offer.call_type != CallType::Video {
            return Err("Camera is unavailable on an incoming voice call.");
        }
        if !daemon_direct_video {
            return Err("Video calling is unavailable on this daemon.");
        }
        if self.camera_source_off {
            return Err("Camera source is set to off; restart without --camera off.");
        }
        self.direct_camera = !self.direct_camera;
        Ok(self.direct_camera)
    }

    pub(super) fn toggle_conference_mic(&mut self) -> bool {
        self.conference_muted = !self.conference_muted;
        self.conference_muted
    }

    pub(super) fn toggle_conference_camera(
        &mut self,
        daemon_conference_video: bool,
    ) -> Result<bool, &'static str> {
        if !daemon_conference_video {
            return Err("Conference video is unavailable on this daemon.");
        }
        if self.camera_source_off {
            return Err("Camera source is set to off; restart without --camera off.");
        }
        self.conference_camera = !self.conference_camera;
        Ok(self.conference_camera)
    }
}

pub(super) async fn run(remote: &Remote, command: CallsCommand, json: bool) -> Result<()> {
    if json {
        bail!("use calls monitor --json for passive observation; dial and answer are interactive sessions");
    }
    if !std::io::stdin().is_terminal() {
        bail!("interactive calls require a terminal; use calls monitor --json to observe without devices");
    }
    let (cancellation, _signals) = listen_cancellation()?;
    let (mut control, _) = tokio::select! {
        _=cancellation.wait()=>return Err(failure(130,"client_interrupted","call connection cancelled")),
        result=Control::connect(remote)=>result?,
    };
    control.cancellation = Some(cancellation.clone());
    if !control.capabilities.direct_audio && !control.capabilities.conference_audio {
        bail!("voice calling is unavailable on this daemon");
    }
    if control.format != CallAudioFormat::default() {
        bail!("unsupported negotiated call audio format");
    }
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let result = match command {
        CallsCommand::Monitor { audio, media } => {
            let prefs = ResolvedMediaPrefs::from_incoming(&media)?;
            monitor(
                remote,
                &mut control,
                &audio,
                &prefs,
                &mut input,
                &cancellation,
            )
            .await
        }
        other => {
            let (action, options, source) = start::participation(&control, other)?;
            participate(
                remote,
                &mut control,
                &options,
                action,
                &source,
                &mut input,
                &cancellation,
            )
            .await
        }
    };
    control.close().await;
    result
}

fn exact_offer(offer: Option<&CallOffer>, requested: Option<&str>) -> Result<CallOffer> {
    let offer = offer.context("no current incoming call; answer never waits for a new caller")?;
    if requested.is_some_and(|id| id != offer.call_id) {
        bail!("offer_expired: that call is no longer offered");
    }
    Ok(offer.clone())
}

fn conference_invitation(control: &Control, group: &str) -> Result<CallConferenceInvitation> {
    let mut matches = control
        .conference_invitations
        .iter()
        .filter(|item| item.group_id == group);
    let selected = matches
        .next()
        .context("no current invitation for this group; join never creates a room")?
        .clone();
    ensure!(
        matches.next().is_none(),
        "more than one invitation for this group; wait for a current unambiguous invitation"
    );
    Ok(selected)
}

fn request_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn daemon_video_available(control: &Control) -> bool {
    control.capabilities.direct_video || control.capabilities.conference_video
}

async fn ready(control: &mut Control, enabled: bool) -> Result<()> {
    let video = if enabled {
        let daemon_video = daemon_video_available(control);
        tokio::task::spawn_blocking(move || super::video::client_video_capabilities(daemon_video))
            .await
            .context("video capability probe failed")?
    } else {
        None
    };
    control
        .command(CallCommand::Ready {
            request_id: request_id(),
            ready: enabled,
            format: control.format,
            scope: Some(CallReadyScope::All),
            video,
        })
        .await?;
    Ok(())
}

fn print_offer_prompt(
    offer: &CallOffer,
    staging: &MonitorStaging,
    camera_source: &super::video::CameraSource,
    daemon_direct_video: bool,
) {
    let kind_label = match offer.call_type {
        CallType::Video => "video",
        CallType::Voice => "voice",
    };
    let mic = if staging.direct_muted { "MUTED" } else { "ON" };
    let cam = if offer.call_type == CallType::Video && daemon_direct_video {
        if staging.direct_camera {
            format!("ON ({})", camera_source.label())
        } else {
            "OFF".into()
        }
    } else if offer.call_type == CallType::Video {
        "OFF (daemon video unavailable)".into()
    } else {
        "N/A (voice call)".into()
    };
    let controls = if offer.call_type == CallType::Video && daemon_direct_video {
        "[a] Accept  [m] Toggle mic  [v] Toggle camera  [d] Dismiss here  [r] Reject call"
    } else {
        "[a] Accept  [m] Toggle mic  [d] Dismiss here  [r] Reject call"
    };
    eprintln!(
        "Incoming {kind_label} call from {} ({})\nStaged: Mic {mic} | Camera {cam}\n{controls}",
        super::levels::clean_label(&offer.caller_id, 64),
        super::levels::clean_label(&offer.call_id, 64),
    );
}

fn print_conference_staging(
    staging: &MonitorStaging,
    camera_source: &super::video::CameraSource,
    daemon_conference_video: bool,
) {
    let mic = if staging.conference_muted {
        "MUTED"
    } else {
        "ON"
    };
    let cam = if daemon_conference_video {
        if staging.conference_camera {
            format!("ON ({})", camera_source.label())
        } else {
            "OFF".into()
        }
    } else {
        "N/A".into()
    };
    let controls = if daemon_conference_video {
        "[j N] Join  [m] Toggle mic  [v] Toggle camera"
    } else {
        "[j N] Join  [m] Toggle mic"
    };
    eprintln!("Staged join: Mic {mic} | Camera {cam}\n{controls}");
}

async fn monitor(
    remote: &Remote,
    control: &mut Control,
    options: &AudioOptions,
    prefs: &ResolvedMediaPrefs,
    input: &mut Input,
    cancellation: &Cancellation,
) -> Result<()> {
    // Readiness declares this interactive client's ability to prepare devices;
    // it does not open or continuously capture microphone or camera while waiting.
    ready(control, true).await?;
    eprintln!("{MONITOR_WAITING}");
    let mut state = start::MonitorState {
        shown: None,
        dismissed: None,
        renew_after_terminal: false,
        shown_invitations: Vec::new(),
        staging: MonitorStaging::new(prefs.muted, prefs.camera_off, prefs.camera_source.is_off()),
    };
    let env = start::MonitorEnv {
        remote,
        options,
        prefs,
        cancellation,
    };
    loop {
        start::show_monitor_prompts(control, prefs, &mut state);
        tokio::select! {
            _ = cancellation.wait() => return Ok(()),
            event = control.next_event() => {
                let event = event?;
                control.update(&event);
                if state.renew_after_terminal
                    && matches!(event, CallEvent::Availability { availability } if !availability.busy)
                {
                    state.renew_after_terminal = false;
                    restore_monitor_readiness(control).await?;
                }
            }
            line = input.next_line() => {
                let Some(line) = line? else { return Ok(()); };
                if start::handle_monitor_line(&env, control, input, &mut state, &line).await? {
                    return Ok(());
                }
            }
        }
    }
}

pub(super) async fn restore_monitor_readiness(control: &mut Control) -> Result<()> {
    ready(control, true).await
}

enum Participation {
    Dial {
        contact: String,
        call_type: CallType,
        camera_enabled: bool,
        muted: bool,
    },
    ConferenceStart {
        group: String,
        invitees: Vec<String>,
        call_type: CallType,
        camera_enabled: bool,
        muted: bool,
    },
    ConferenceJoin {
        invitation: CallConferenceInvitation,
        camera_enabled: bool,
        muted: bool,
    },
    Answer {
        target: AnswerTarget,
        camera_enabled: bool,
        muted: bool,
    },
}

struct AnswerTarget {
    call_id: String,
    revision: u32,
    call_type: CallType,
}
impl From<CallOffer> for AnswerTarget {
    fn from(offer: CallOffer) -> Self {
        Self {
            call_id: offer.call_id,
            revision: offer.revision,
            call_type: offer.call_type,
        }
    }
}
fn pin_answer(control: &Control, requested: Option<&str>) -> Result<AnswerTarget> {
    if let Some(offer) = control
        .offer
        .as_ref()
        .filter(|offer| requested.is_none_or(|id| id == offer.call_id))
    {
        return Ok(exact_offer(Some(offer), requested)?.into());
    }
    if let Some(offer) = control
        .pending_offer
        .as_ref()
        .filter(|offer| requested.is_none_or(|id| id == offer.call_id))
    {
        return Ok(AnswerTarget {
            call_id: offer.call_id.clone(),
            revision: offer.revision,
            call_type: offer.call_type,
        });
    }
    bail!("offer_expired: no matching current call; answer never waits for a new caller")
}
async fn await_exact_offer(
    control: &mut Control,
    target: &AnswerTarget,
    cancellation: &Cancellation,
) -> Result<CallOffer> {
    timeout(Duration::from_secs(30), async {
        loop {
            if let Some(offer) = control
                .offer
                .as_ref()
                .filter(|offer| offer.call_id == target.call_id)
            {
                return Ok(offer.clone());
            }
            if control
                .pending_offer
                .as_ref()
                .is_none_or(|offer| offer.call_id != target.call_id)
            {
                bail!("offer_expired: the selected call ended or was replaced");
            }
            let event = tokio::select! {
                _=cancellation.wait()=>return Err(failure(130,"client_interrupted","call preparation cancelled before answer")),
                event=control.next_event()=>event?,
            };
            control.update(&event);
            if let CallEvent::Error { code } = event {
                bail!("call preparation failed: {}", serde_json::to_value(code)?);
            }
        }
    })
    .await
    .context("the selected call did not become ready; no answer was submitted")?
}

struct ActiveCallIntent {
    header_title: String,
    peer_label: String,
    is_conference: bool,
    video_allowed: bool,
    initial_camera: bool,
    initial_muted: bool,
    camera_source: super::video::CameraSource,
}

async fn participate(
    remote: &Remote,
    control: &mut Control,
    options: &AudioOptions,
    action: Participation,
    camera_source: &super::video::CameraSource,
    input: &mut Input,
    cancellation: &Cancellation,
) -> Result<()> {
    // For late answers the exact ID/revision was captured before device startup.
    // The server revalidates it atomically; failure never targets the next offer.
    let device_options = AudioDeviceOptions::from(options);
    let mut audio = tokio::select! {
        _=cancellation.wait()=>return Err(failure(130,"client_interrupted","device preparation cancelled; no call was placed or answered")),
        audio=LocalAudio::open(&device_options)=>audio?,
    };
    eprintln!("{}", audio.startup_summary);
    let scope = start::participation_scope(&action);
    let daemon_video = daemon_video_available(control);
    let video_caps =
        tokio::task::spawn_blocking(move || super::video::client_video_capabilities(daemon_video))
            .await
            .context("video capability probe failed")?;
    control
        .command(CallCommand::Ready {
            request_id: request_id(),
            ready: true,
            format: control.format,
            scope: Some(scope),
            video: video_caps,
        })
        .await?;
    let (command, intent) =
        start::claim_command(control, action, camera_source, cancellation).await?;
    let claim = control.command(command).await?;
    let call_id = claim
        .call_id
        .context("call claim did not return a call ID")?;
    let owner_token = claim
        .owner_token
        .context("call claim did not grant media ownership")?;
    let mut call = OwnedCall {
        call_id,
        owner_token,
        media: None,
    };
    let outcome = owned_call(
        remote,
        control,
        &mut call,
        &mut audio,
        intent,
        input,
        cancellation,
    )
    .await;
    if let Err(error) = &outcome {
        debug_call(
            "session",
            format_args!("call {0} failed: {error:#}", call.call_id),
        );
    }
    audio.request_stop();
    // Any local failure requests termination; a lost connection or response is
    // reported as uncertain. An accepted command alone never proves remote end.
    // Teardown is issued once even when the user signal remains latched. Its
    // existing eight-second limit still bounds an unresponsive remote operation.
    let ended = call.finish(control, matches!(&outcome, Ok(true))).await;
    let stopped = audio.stop().await;
    ended?;
    stopped?;
    outcome.map(|_| ())
}

pub(super) struct OwnedCall {
    pub(super) call_id: String,
    pub(super) owner_token: String,
    pub(super) media: Option<MediaClient>,
}
impl OwnedCall {
    pub(super) async fn finish(&mut self, control: &mut Control, terminal: bool) -> Result<()> {
        // Dropping a live media attachment revokes its control owner. Retain it
        // until explicit end reaches terminal evidence or the bounded attempt
        // reports uncertainty. Capture and playback are stopped by the caller.
        let result = if terminal {
            Ok(())
        } else {
            terminate_owned(control, &self.call_id).await
        };
        if let Some(media) = self.media.take() {
            debug_call(
                "media",
                format_args!(
                    "local socket drop after {} PCM writes and {} video writes",
                    media.pcm_writes, media.video_writes
                ),
            );
        }
        result
    }
}

pub(super) async fn attach_media(
    remote: &Remote,
    control: &Control,
    call_id: &str,
    owner_token: &str,
) -> Result<MediaClient> {
    MediaClient::attach(&endpoint(remote)?, control, call_id, owner_token)
        .await
        .map_err(map_client_error)
}

async fn next_media(media: &mut Option<MediaClient>) -> Result<Message> {
    match media {
        Some(media) => media.next_message().await,
        None => std::future::pending().await,
    }
}

enum PendingKind {
    Mute(bool),
    Camera(bool),
    Invite,
}

async fn ensure_video_capture(
    capture: &mut Option<super::video::LocalVideoCapture>,
    camera_enabled: &mut bool,
    source: &super::video::CameraSource,
    media: Option<&MediaClient>,
    levels: &mut super::levels::CallLevels,
) -> bool {
    if !*camera_enabled {
        capture.take();
        return false;
    }
    if capture.is_some() {
        return false;
    }
    let Some(media) = media else {
        return false;
    };
    let Some(format) = media
        .video_send_track
        .as_ref()
        .and_then(CallTrack::video_format)
    else {
        *camera_enabled = false;
        levels.set_camera(Some(false));
        levels.notice("Outgoing video track unavailable; staying on audio.");
        return true;
    };
    let source_owned = source.clone();
    let started = tokio::task::spawn_blocking(move || {
        super::video::LocalVideoCapture::start(&source_owned, format)
    })
    .await
    .map_err(|err| anyhow::anyhow!("camera startup worker failed: {err}"))
    .and_then(|res| res);
    match started {
        Ok(started) => {
            *capture = Some(started);
            levels.notice(&format!(
                "Camera active ({}, {:?}).",
                source.label(),
                format.codec
            ));
            false
        }
        Err(error) => {
            *camera_enabled = false;
            levels.set_camera(Some(false));
            levels.notice(&format!("Camera start failed; staying on audio ({error})."));
            true
        }
    }
}

/// Maximum time to wait for `/socket` to report `CallState::Ended` after `/media`
/// closes during a remote hangup before treating the closed media socket as an error.
const MEDIA_CLOSED_END_GRACE: Duration = Duration::from_secs(10);

fn media_closed_grace_expired(media_closed_at: Option<Instant>, now: Instant) -> bool {
    media_closed_at.is_some_and(|at| now.saturating_duration_since(at) >= MEDIA_CLOSED_END_GRACE)
}

async fn owned_call(
    remote: &Remote,
    control: &mut Control,
    call: &mut OwnedCall,
    audio: &mut LocalAudio,
    intent: ActiveCallIntent,
    input: &mut Input,
    cancellation: &Cancellation,
) -> Result<bool> {
    let call_id = call.call_id.as_str();
    let owner_token = call.owner_token.as_str();
    let format = AudioFormat::new(
        control.format.sample_rate,
        control.format.channels,
        control.format.frame_ms,
    )?;
    let media = &mut call.media;
    let muted = intent.initial_muted;
    let camera_enabled = intent.initial_camera && intent.video_allowed;
    let pending = std::collections::BTreeMap::<String, (Instant, PendingKind)>::new();
    let interaction = super::interaction::Interaction::new();
    let device_change = DeviceChange(None);
    let mut tick = tokio::time::interval(Duration::from_millis(u64::from(control.format.frame_ms)));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut levels = super::levels::CallLevels::new();
    levels.configure_header(
        intent.header_title.clone(),
        intent.video_allowed.then_some(camera_enabled),
        intent.video_allowed.then(|| intent.camera_source.label()),
        intent.is_conference,
    );
    levels.microphone(&[], muted);
    if !levels.is_interactive() {
        eprintln!(
            "Call {}\n{CALL_KEYS}",
            super::levels::clean_label(call_id, 80)
        );
    } else {
        levels.notice(&format!(
            "Connecting {}...",
            super::levels::clean_label(&intent.peer_label, 48)
        ));
    }
    let mut meter_tick = tokio::time::interval(Duration::from_millis(80));
    meter_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut ui = call_loop::CallUi {
        levels,
        device_change,
        interaction,
        pending,
        media_closed_err: None,
        media_closed_at: None,
        video_capture: None,
        speaker_enabled: true,
        camera_enabled,
        muted,
    };
    let env = call_loop::CallEnv {
        remote,
        call_id,
        owner_token,
        intent: &intent,
        format,
        cancellation,
    };
    loop {
        if cancellation.is_cancelled() {
            return Ok(false);
        }
        if let Some(ended) = call_loop::apply_call_view(control, call_id, media, &mut ui.levels)? {
            return Ok(ended);
        }
        call_loop::report_invitation_results(control, call_id, &mut ui.levels);
        call_loop::sync_call_media(control, call_id, media, audio, &mut ui)?;
        if control
            .call
            .as_ref()
            .is_some_and(|view| view.call_id == call_id && view.state == CallState::Connected)
            && media.is_none()
            && ui.media_closed_at.is_none()
        {
            if let Some(ended) =
                call_loop::attach_call_media(&env, control, media, audio, &mut ui).await?
            {
                return Ok(ended);
            }
        }
        tokio::select! {
            _=cancellation.wait()=>return Ok(false),
            line=input.next_line()=>{
                let Some(line)=line? else{return Ok(false);};
                if let Some(ended) =
                    call_loop::on_call_line(&env, control, media.as_ref(), audio, &mut ui, &line).await?
                {
                    return Ok(ended);
                }
            }
            _=ui.interaction.completed(&mut ui.levels)=>{},
            replacement=ui.device_change.completed()=>{
                call_loop::on_device_change(replacement, audio, &mut ui);
            }
            event=control.next_event()=>{
                let event=event?;
                control.update(&event);
                if let Some(ended) =
                    call_loop::on_call_event(event, &env, control, media, audio, &mut ui).await?
                {
                    return Ok(ended);
                }
            }
            message=next_media(media)=>{
                call_loop::on_media_message(message, &env, control, media, audio, &mut ui)?;
            }
            _=meter_tick.tick()=>{
                call_loop::on_meter_tick(media, &mut ui)?;
            }
            _=tick.tick()=>{
                call_loop::on_audio_tick(&env, media, audio, &mut ui).await?;
            }
        }
    }
}

struct DeviceChange(Option<tokio::task::JoinHandle<Result<LocalAudio>>>);
impl DeviceChange {
    async fn completed(&mut self) -> Result<LocalAudio> {
        match self.0.as_mut() {
            Some(task) => task.await.context("device worker stopped")?,
            None => std::future::pending().await,
        }
    }
}
impl Drop for DeviceChange {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

pub(super) async fn terminate_owned(control: &mut Control, call_id: &str) -> Result<()> {
    let cancellation = control.cancellation.take();
    let result = terminate(control, call_id).await;
    control.cancellation = cancellation;
    result
}

async fn terminate(control: &mut Control, call_id: &str) -> Result<()> {
    timeout(Duration::from_secs(8), async {
        // A claim result can precede its owned state event. Keep the exact call
        // identity while waiting for the revision needed by cancel or hangup.
        let call = loop {
            if let Some(call) = control.call.as_ref().filter(|call| call.call_id == call_id) {
                match call.state {
                    CallState::Ended => return Ok(()),
                    CallState::Uncertain => {
                        bail!("termination outcome unknown; check calls status before retrying")
                    }
                    _ => break call.clone(),
                }
            }
            let event = control.next_event().await?;
            control.update(&event);
            if matches!(event, CallEvent::Availability { availability } if !availability.busy) {
                return Ok(());
            }
        };
        if call.state != CallState::Ending {
            let command = if call.direction == wechat_core::call_types::CallDirection::Outgoing
                && matches!(call.state, CallState::Dialing | CallState::Ringing)
            {
                CallCommand::Cancel {
                    request_id: request_id(),
                    call_id: call_id.into(),
                    expected_revision: call.revision,
                }
            } else {
                CallCommand::Hangup {
                    request_id: request_id(),
                    call_id: call_id.into(),
                    expected_revision: call.revision,
                }
            };
            if let Err(error) = control.command(command).await {
                if control
                    .call
                    .as_ref()
                    .is_some_and(|view| view.call_id == call_id && view.state == CallState::Ended)
                    || !control.availability.busy
                {
                    return Ok(());
                }
                return Err(error)
                    .context("termination outcome unknown; check calls status before retrying");
            }
        }
        loop {
            if control
                .call
                .as_ref()
                .is_some_and(|call| call.call_id == call_id && call.state == CallState::Ended)
            {
                return Ok(());
            }
            let event = control.next_event().await?;
            control.update(&event);
            match event {
                CallEvent::State { call }
                    if call.call_id == call_id && call.state == CallState::Uncertain =>
                {
                    bail!("termination outcome unknown; check calls status before retrying")
                }
                CallEvent::Availability { availability } if !availability.busy => return Ok(()),
                _ => {}
            }
        }
    })
    .await
    .context("termination outcome unknown; check calls status before retrying")?
}

#[cfg(test)]
mod tests {
    use super::super::tests::{hello, remote};
    use super::*;
    use tokio::sync::oneshot;
    use wechat_core::call_types::{CallCommandStatus, CallKind};

    #[test]
    fn monitor_staging_toggles_mic_and_camera_independently_before_answer_or_join() {
        let mut staging = MonitorStaging::new(false, false, false);
        let video_offer = CallOffer {
            call_id: "video-1".into(),
            revision: 1,
            kind: CallKind::Direct,
            call_type: CallType::Video,
            caller_id: "alice".into(),
        };
        staging.reset_for_offer(&video_offer, false, false, true);
        assert!(!staging.direct_muted);
        assert!(staging.direct_camera);
        assert!(staging.toggle_direct_mic());
        assert_eq!(staging.toggle_direct_camera(&video_offer, true), Ok(false));
        assert_eq!(staging.toggle_direct_camera(&video_offer, true), Ok(true));

        let voice_offer = CallOffer {
            call_type: CallType::Voice,
            ..video_offer.clone()
        };
        staging.reset_for_offer(&voice_offer, false, false, true);
        assert!(!staging.direct_camera);
        assert!(staging.toggle_direct_camera(&voice_offer, true).is_err());
        assert!(staging.toggle_direct_mic());

        // Conference join defaults to camera off and allows toggling both independently.
        assert!(!staging.conference_camera);
        assert_eq!(staging.toggle_conference_camera(true), Ok(true));
        assert!(staging.toggle_conference_mic());
        assert!(staging.toggle_conference_camera(false).is_err());
    }

    #[tokio::test]
    async fn losing_answer_preserves_exact_offer_and_does_not_claim_a_new_caller() {
        use wechat_core::call_types::{CallErrorCode, CallKind, CallOffer};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (checked, wait_checked) = oneshot::channel();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            super::super::tests::assert_client_hello(&mut socket).await;
            let mut initial = hello();
            if let CallEvent::Hello {
                capabilities,
                current_offer,
                ..
            } = &mut initial
            {
                capabilities.direct_audio = true;
                *current_offer = Some(CallOffer {
                    call_id: "original-offer".into(),
                    revision: 7,
                    kind: CallKind::Direct,
                    call_type: wechat_core::call_types::CallType::Voice,
                    caller_id: "alice".into(),
                });
            }
            socket
                .send(Message::Text(
                    serde_json::to_string(&initial).unwrap().into(),
                ))
                .await
                .unwrap();
            let Message::Text(text) = socket.next().await.unwrap().unwrap() else {
                panic!("expected control command");
            };
            let command: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(command["type"], "call.answer");
            assert_eq!(command["callId"], "original-offer");
            assert_eq!(command["expectedRevision"], 7);
            let result = CallEvent::CommandResult {
                request_id: command["requestId"].as_str().unwrap().into(),
                status: CallCommandStatus::Error,
                call_id: None,
                owner_token: None,
                code: Some(CallErrorCode::AlreadyClaimed),
            };
            socket
                .send(Message::Text(
                    serde_json::to_string(&result).unwrap().into(),
                ))
                .await
                .unwrap();
            let offer = CallEvent::Offered {
                offer: CallOffer {
                    call_id: "different-offer".into(),
                    revision: 1,
                    kind: CallKind::Direct,
                    call_type: wechat_core::call_types::CallType::Voice,
                    caller_id: "bob".into(),
                },
            };
            socket
                .send(Message::Text(serde_json::to_string(&offer).unwrap().into()))
                .await
                .unwrap();
            assert!(timeout(Duration::from_millis(50), socket.next())
                .await
                .is_err());
            checked.send(()).unwrap();
            assert!(matches!(
                socket.next().await.unwrap().unwrap(),
                Message::Close(_)
            ));
        });
        let (mut control, _) = Control::connect(&remote(address)).await.unwrap();
        assert!(super::exact_offer(None, None).is_err());
        assert!(super::exact_offer(control.offer.as_ref(), Some("different-offer")).is_err());
        let offer = super::exact_offer(control.offer.as_ref(), Some("original-offer"))
            .unwrap()
            .clone();
        let error = match control
            .command(CallCommand::Answer {
                request_id: "claim-one".into(),
                call_id: offer.call_id,
                expected_revision: offer.revision,
                camera_enabled: None,
                muted: None,
            })
            .await
        {
            Ok(_) => panic!("losing claim was accepted"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("already_claimed"));
        wait_checked.await.unwrap();
        control.close().await;
        server.await.unwrap();
    }

    #[test]
    fn media_closed_grace_allows_slow_remote_exit_before_timing_out() {
        let closed_at = Instant::now();
        assert!(!media_closed_grace_expired(None, closed_at));
        assert!(!media_closed_grace_expired(
            Some(closed_at),
            closed_at + Duration::from_secs(2)
        ));
        assert!(!media_closed_grace_expired(
            Some(closed_at),
            closed_at + MEDIA_CLOSED_END_GRACE - Duration::from_millis(1)
        ));
        assert!(media_closed_grace_expired(
            Some(closed_at),
            closed_at + MEDIA_CLOSED_END_GRACE
        ));
    }
}
