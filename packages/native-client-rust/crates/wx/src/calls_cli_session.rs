//! Headless, agent-drivable call session engine and local IPC CLI (`wx calls session`).
//!
//! Runs a persistent Calls Protocol v3 client without requiring a TTY, alternate screen
//! buffer, or physical audio/camera hardware. Agents can drive one or many named sessions
//! via sequential shell commands over local IPC (`start`, `dial`, `answer`, `reject`,
//! `hangup`, `conference`, `mute`, `unmute`, `camera`, `audio`, `video`, `wait`,
//! `status`, `events`, `snapshot`, `record`, `stop`) or drive a single process over
//! `--stdio` NDJSON.

use super::{endpoint, map_client_error, Control};
use crate::{failure, parent_watch::ParentWatch, Output, Remote};
use anyhow::{anyhow, bail, ensure, Context, Result};
use clap::{Args, Subcommand};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{broadcast, mpsc, oneshot, watch, Notify, Semaphore},
    time::timeout,
};
use tokio_tungstenite::tungstenite::Message;
use wechat_call_client::{
    inspect::{CallMediaInspector, CallRecorder, MediaInspectionReport, RecordingReport},
    media::MediaClient,
    synthetic_audio::{AudioSinkSpec, AudioSourceSpec, CallAudioIo},
    transport::{event_json, parse_call_event_str, send_json},
    video::{client_video_capabilities_with_receive, CameraSource, LocalVideoCapture},
};
use wechat_calls::audio::AudioFormat;
use wechat_core::{
    call_types::{
        CallAudioFormat, CallCommand, CallCommandStatus, CallConferenceInvitation, CallDirection,
        CallEvent, CallReadyScope, CallState, CallTarget, CallTrack, CallTrackDirection, CallType,
        CallVideoCodec,
    },
    calls::pcm_envelope::{MediaPayloadKind, WireMediaFrame},
};

const EVENT_BUFFER_CAP: usize = 4096;
const MEDIA_CLOSED_END_GRACE: Duration = Duration::from_secs(10);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_IPC_LINE_BYTES: usize = 256 * 1024;
const MAX_EVENT_LOG_BYTES: u64 = 16 * 1024 * 1024;
const STDIO_QUEUE_CAP: usize = 512;
const SHUTDOWN_RECORDING_DRAIN_TIMEOUT: Duration = Duration::from_secs(60);

/// Connection details captured by `main.rs` so `wx calls session start` can spawn
/// `wx calls session run` without placing bearer tokens on command-line arguments.
#[derive(Clone, Debug)]
pub(crate) struct SessionSpawnContext {
    pub(crate) endpoint: String,
    pub(crate) account: String,
    pub(crate) token_file: Option<PathBuf>,
    pub(crate) ephemeral_token: Option<String>,
    pub(crate) ca_cert_file: Option<PathBuf>,
}

/// Identifies a running local call session by name or explicit directory.
#[derive(Args, Clone, Debug, Default)]
pub(crate) struct SessionTargetArgs {
    /// Named session to target (defaults to "default").
    #[arg(long, default_value = "default")]
    pub(crate) session: String,
    /// Explicit private session directory instead of the default runtime directory.
    #[arg(long)]
    pub(crate) dir: Option<PathBuf>,
}

/// Shared options for starting or running a headless call session.
#[derive(Args, Clone, Debug)]
pub(crate) struct SessionRunOptions {
    /// Session name used to address this session from other wx calls session commands.
    #[arg(long, default_value = "default")]
    pub(crate) name: String,
    /// Explicit private directory for this session's socket, event log, snapshots and recordings.
    #[arg(long)]
    pub(crate) dir: Option<PathBuf>,
    /// Advertise call readiness immediately so incoming direct offers and conference invitations arrive.
    #[arg(long)]
    pub(crate) ready: bool,
    /// Outgoing audio source: silence, tone[:HZ[:AMP[:ON_MS:OFF_MS]]], file:PATH[:loop|:once], or device[:ID].
    #[arg(long, default_value = "silence")]
    pub(crate) audio: String,
    /// Incoming audio sink: null (headless metering/recording only) or device[:ID].
    #[arg(long, default_value = "null")]
    pub(crate) output: String,
    /// Outgoing video source: test, smpte, color:NAME|#RRGGBB, file:PATH, off, auto, or a device path.
    #[arg(long, default_value = "test")]
    pub(crate) video: String,
    /// Preferred incoming video codec: jpeg (decoded RGB inspection/snapshots), h265, or h264.
    #[arg(long, default_value = "jpeg", value_parser = ["jpeg", "h265", "h264"])]
    pub(crate) receive_video_codec: String,
    /// Automatically record each call's TX/RX WAV audio and RX video into this directory.
    #[arg(long)]
    pub(crate) record_dir: Option<PathBuf>,
    /// Periodically save decoded remote video snapshots every N milliseconds (0 disables).
    #[arg(long, default_value_t = 0)]
    pub(crate) snapshot_interval: u64,
    /// Emit media.stats events every N milliseconds while media is attached (0 disables).
    #[arg(long, default_value_t = 1000)]
    pub(crate) stats_interval: u64,
    /// Stop automatically after this many idle seconds with no active call or commands (0 disables).
    #[arg(long, default_value_t = 600)]
    pub(crate) idle_timeout: u64,
}

#[derive(Subcommand, Clone, Debug)]
pub(crate) enum SessionCommand {
    /// Start a detached headless call session in the background and wait until ready.
    Start {
        #[command(flatten)]
        options: SessionRunOptions,
    },
    /// Run a headless call session in the foreground, optionally driven over NDJSON stdin/stdout.
    Run {
        #[command(flatten)]
        options: SessionRunOptions,
        /// Read NDJSON commands from stdin and emit NDJSON events and replies on stdout.
        #[arg(long)]
        stdio: bool,
        /// Disable the local IPC socket (for isolated --stdio runs).
        #[arg(long)]
        no_ipc: bool,
        /// Stop gracefully when the parent process that started this foreground session exits.
        #[arg(long)]
        exit_with_parent: bool,
    },
    /// List local call sessions and report whether each is running.
    List {
        /// Parent directory containing named session folders; defaults to the standard runtime folder.
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Stop a running headless call session cleanly.
    Stop {
        /// Session name to stop (defaults to "default").
        #[arg(default_value = "default")]
        name: String,
        /// Explicit private session directory to stop instead of resolving by name.
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Disconnect without first hanging up any active owned call.
        #[arg(long)]
        no_hangup: bool,
        /// Seconds to wait for the session process to exit (1 to 120).
        #[arg(long, default_value_t = 65, value_parser = clap::value_parser!(u64).range(1..=120))]
        timeout: u64,
    },
    /// Show the session's current call state, offers, peer status, controls and live media metrics.
    Status {
        #[command(flatten)]
        target: SessionTargetArgs,
    },
    /// Read buffered session events or follow live events as NDJSON.
    Events {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Return only events with sequence number strictly greater than this value.
        #[arg(long, default_value_t = 0)]
        after: u64,
        /// Maximum number of buffered events to return when not following.
        #[arg(long, default_value_t = 200)]
        limit: usize,
        /// Keep streaming new events as NDJSON lines until interrupted or the session stops.
        #[arg(long)]
        follow: bool,
    },
    /// Block until a matching call event or media threshold is observed, or fail on timeout.
    Wait(Box<SessionWaitArgs>),
    /// Enable or disable readiness for incoming offers and conference invitations.
    Ready {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Desired readiness state: on or off.
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Place a direct voice or video call from a running session.
    Dial {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Contact ID to call, from wx contacts list.
        contact: String,
        /// Start a video call instead of a voice call.
        #[arg(long)]
        video: bool,
        /// Start with the microphone muted.
        #[arg(long)]
        muted: bool,
        /// Start a video call with the camera turned off.
        #[arg(long)]
        camera_off: bool,
        /// Override the outgoing audio source for this call.
        #[arg(long)]
        audio: Option<String>,
        /// Override the outgoing video source for this call.
        #[arg(long)]
        video_source: Option<String>,
    },
    /// Answer the current incoming direct call offer in a running session.
    Answer {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Incoming call ID to answer; omit to answer the current offer.
        call_id: Option<String>,
        /// Start with the microphone muted.
        #[arg(long)]
        muted: bool,
        /// Start a video call with the camera turned off.
        #[arg(long)]
        camera_off: bool,
        /// Override the outgoing audio source for this call.
        #[arg(long)]
        audio: Option<String>,
        /// Override the outgoing video source for this call.
        #[arg(long)]
        video_source: Option<String>,
    },
    /// Reject the current incoming direct call offer in a running session.
    Reject {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Incoming call ID to reject; omit to reject the current offer.
        call_id: Option<String>,
    },
    /// Cancel or hang up the session's active owned call and wait for terminal cleanup.
    Hangup {
        #[command(flatten)]
        target: SessionTargetArgs,
    },
    /// Start, join, or invite contacts into a group conference from a running session.
    Conference {
        #[command(subcommand)]
        command: Option<SessionConferenceCommand>,
    },
    /// Mute the local microphone and notify the peer or conference.
    Mute {
        #[command(flatten)]
        target: SessionTargetArgs,
    },
    /// Unmute the local microphone and notify the peer or conference.
    Unmute {
        #[command(flatten)]
        target: SessionTargetArgs,
    },
    /// Turn the local camera on or off during a video call.
    Camera {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Desired camera state: on or off.
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Say whether you watch the other side's video; watching is on when a call starts.
    ///
    /// While it is off, the daemon doesn't decode or deliver video and asks for less of it.
    /// Turning it on again asks for a full picture. Audio and the local camera are
    /// unaffected. A daemon older than 3.6.0 ends the call when it gets this command.
    Watch {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Desired state: on or off.
        #[arg(value_parser = ["on", "off"])]
        state: String,
        /// Receive video track ID; omit to apply to every track, including later ones.
        #[arg(long)]
        track: Option<u32>,
    },
    /// Clear queued outgoing audio and advance the send audio track generation.
    ClearAudio {
        #[command(flatten)]
        target: SessionTargetArgs,
    },
    /// Clear queued outgoing video without turning the camera off and advance
    /// the send video track generation.
    ClearVideo {
        #[command(flatten)]
        target: SessionTargetArgs,
    },
    /// Switch the outgoing audio source (silence, tone:..., file:..., device[:ID]) live.
    Audio {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Outgoing audio source specification.
        source: String,
    },
    /// Switch the outgoing video source (test, smpte, color:..., file:..., off, auto, device) live.
    Video {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Outgoing video source specification.
        source: String,
    },
    /// Request a remote video keyframe from the daemon.
    Keyframe {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Receive video track ID; omit to request on every active receive video track.
        #[arg(long)]
        track: Option<u32>,
    },
    /// Save the latest decoded remote video frame(s) to JPEG or PNG for visual inspection.
    Snapshot {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Receive video track ID; omit to snapshot all decoded remote video tracks.
        #[arg(long)]
        track: Option<u32>,
        /// Output image file path (.jpg or .png) or directory; defaults to the session snapshots folder.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Start or stop recording call audio and video streams.
    Record {
        #[command(subcommand)]
        command: Option<SessionRecordCommand>,
    },
}

impl SessionCommand {
    /// Returns true only for commands that connect to a WeChat daemon directly.
    pub(crate) fn needs_daemon(&self) -> bool {
        matches!(self, Self::Start { .. } | Self::Run { .. })
    }
}

#[derive(Subcommand, Clone, Debug)]
pub(crate) enum SessionConferenceCommand {
    /// Start a group voice or video conference from a running session.
    Start {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Group ID, ending in @chatroom, to start the conference in.
        group: String,
        /// Contact ID to invite; repeat for several.
        #[arg(long = "invite", required = true)]
        invitees: Vec<String>,
        /// Start a video conference instead of voice-only.
        #[arg(long)]
        video: bool,
        /// Start with the microphone muted.
        #[arg(long)]
        muted: bool,
        /// Start a video conference with the camera turned off.
        #[arg(long)]
        camera_off: bool,
        /// Override the outgoing audio source for this call.
        #[arg(long)]
        audio: Option<String>,
        /// Override the outgoing video source for this call.
        #[arg(long)]
        video_source: Option<String>,
    },
    /// Join a current conference invitation for a group from a running session.
    Join {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Group ID, ending in @chatroom, with an active conference invitation.
        group: String,
        /// Exact invitation ID when more than one invitation exists for the group.
        #[arg(long)]
        invitation_id: Option<String>,
        /// Enable video when joining the conference.
        #[arg(long)]
        video: bool,
        /// Start with the microphone muted.
        #[arg(long)]
        muted: bool,
        /// Join with the camera turned off even when --video is passed.
        #[arg(long)]
        camera_off: bool,
        /// Override the outgoing audio source for this call.
        #[arg(long)]
        audio: Option<String>,
        /// Override the outgoing video source for this call.
        #[arg(long)]
        video_source: Option<String>,
    },
    /// Invite one or more contacts into the session's active conference.
    Invite {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Contact IDs to invite into the active conference.
        #[arg(required = true)]
        contacts: Vec<String>,
    },
}

#[derive(Subcommand, Clone, Debug)]
pub(crate) enum SessionRecordCommand {
    /// Start recording TX/RX WAV audio and RX video for the active call.
    Start {
        #[command(flatten)]
        target: SessionTargetArgs,
        /// Output directory for recordings; defaults to a timestamped folder inside the session directory.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Stop recording and finalize WAV headers, video remuxing and manifest.json.
    Stop {
        #[command(flatten)]
        target: SessionTargetArgs,
    },
}

fn default_wait_timeout() -> u64 {
    30
}

fn default_hz_tolerance() -> f64 {
    25.0
}

#[derive(Args, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct SessionWaitArgs {
    #[command(flatten)]
    #[serde(skip)]
    pub(crate) target: SessionTargetArgs,
    /// Only consider events with sequence number strictly greater than this value.
    #[arg(long, default_value_t = 0)]
    pub(crate) after: u64,
    /// Seconds to wait before failing with a timeout error.
    #[arg(long, default_value_t = 30)]
    #[serde(default = "default_wait_timeout")]
    pub(crate) timeout: u64,
    /// Match events whose type equals one of these values (repeatable).
    #[arg(long = "event")]
    pub(crate) events: Vec<String>,
    /// Restrict matching to events for this call ID.
    #[arg(long)]
    pub(crate) call_id: Option<String>,
    /// Match call.state events reaching one of these states (repeatable).
    #[arg(long = "state", value_parser = ["offered", "dialing", "ringing", "connecting", "connected", "ending", "ended", "uncertain"])]
    pub(crate) states: Vec<String>,
    /// Match call.peer_status events reaching one of these kinds (repeatable).
    #[arg(long = "peer-status", value_parser = ["undefined", "joined", "invited", "acknowledged", "left", "cancelled", "busy", "rejected", "no_response", "unknown"])]
    pub(crate) peer_statuses: Vec<String>,
    /// Match call.control events with this control kind (microphone or camera).
    #[arg(long, value_parser = ["microphone", "camera"])]
    pub(crate) control_kind: Option<String>,
    /// Match call.control events with this muted/enabled boolean value.
    #[arg(long)]
    pub(crate) control_value: Option<bool>,
    /// Match participant.updated, call.control, or call.peer_status for this participant or contact ID.
    #[arg(long)]
    pub(crate) participant: Option<String>,
    /// Match participant.updated events with this membership (invited, joined, left, unknown).
    #[arg(long, value_parser = ["invited", "joined", "left", "unknown"])]
    pub(crate) membership: Option<String>,
    /// Match participant.updated events with this status kind.
    #[arg(long, value_parser = ["undefined", "joined", "invited", "acknowledged", "left", "cancelled", "busy", "rejected", "no_response", "unknown"])]
    pub(crate) participant_status: Option<String>,
    /// Match participant.updated events where microphoneEnabled equals this value.
    #[arg(long)]
    pub(crate) mic: Option<bool>,
    /// Match participant.updated events where cameraEnabled equals this value.
    #[arg(long)]
    pub(crate) camera: Option<bool>,
    /// Match conference.invitations events containing an invitation for this group ID.
    #[arg(long)]
    pub(crate) group: Option<String>,
    /// Wait until received audio frame count reaches at least this value.
    #[arg(long)]
    pub(crate) audio_frames: Option<u64>,
    /// Wait until received audio RMS level reaches at least this dBFS value (e.g. -35).
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) min_rms_db: Option<f64>,
    /// Wait until received audio dominant tone frequency is within --hz-tolerance of this Hz value.
    #[arg(long)]
    pub(crate) dominant_hz: Option<f64>,
    /// Frequency tolerance in Hz used with --dominant-hz.
    #[arg(long, default_value_t = 25.0)]
    #[serde(default = "default_hz_tolerance")]
    pub(crate) hz_tolerance: f64,
    /// Wait until received video frame count reaches at least this value.
    #[arg(long)]
    pub(crate) video_frames: Option<u64>,
    /// Restrict --audio-frames, --min-rms-db, --dominant-hz, or --video-frames to this track ID.
    #[arg(long)]
    pub(crate) track: Option<u32>,
}

impl SessionWaitArgs {
    fn has_media_predicate(&self) -> bool {
        self.audio_frames.is_some()
            || self.min_rms_db.is_some()
            || self.dominant_hz.is_some()
            || self.video_frames.is_some()
    }

    fn has_event_predicate(&self) -> bool {
        !self.events.is_empty()
            || !self.states.is_empty()
            || !self.peer_statuses.is_empty()
            || self.control_kind.is_some()
            || self.control_value.is_some()
            || self.participant.is_some()
            || self.membership.is_some()
            || self.participant_status.is_some()
            || self.mic.is_some()
            || self.camera.is_some()
            || self.group.is_some()
    }

    fn matches_media(&self, report: &MediaInspectionReport) -> bool {
        if let Some(min_frames) = self.audio_frames {
            let frames = match self.track {
                Some(id) => report
                    .audio_receive
                    .iter()
                    .find(|t| t.track_id == id)
                    .map_or(0, |t| t.frames),
                None => report.audio_receive.iter().map(|t| t.frames).sum(),
            };
            if frames < min_frames {
                return false;
            }
        }
        if let Some(min_rms) = self.min_rms_db {
            let rms = match self.track {
                Some(id) => report
                    .audio_receive
                    .iter()
                    .find(|t| t.track_id == id)
                    .map_or(-90.0, |t| t.rms_db),
                None => report
                    .audio_receive
                    .iter()
                    .map(|t| t.rms_db)
                    .fold(-90.0f64, f64::max),
            };
            if rms < min_rms {
                return false;
            }
        }
        if let Some(target_hz) = self.dominant_hz {
            let tol = self.hz_tolerance.abs().max(1.0);
            let matched = match self.track {
                Some(id) => report
                    .audio_receive
                    .iter()
                    .find(|t| t.track_id == id)
                    .and_then(|t| t.dominant_hz)
                    .is_some_and(|hz| (hz - target_hz).abs() <= tol),
                None => report
                    .audio_receive
                    .iter()
                    .filter_map(|t| t.dominant_hz)
                    .any(|hz| (hz - target_hz).abs() <= tol),
            };
            if !matched {
                return false;
            }
        }
        if let Some(min_vframes) = self.video_frames {
            let frames = match self.track {
                Some(id) => report
                    .video_receive
                    .iter()
                    .find(|t| t.track_id == id)
                    .map_or(0, |t| t.frames),
                None => report.video_receive.iter().map(|t| t.frames).sum(),
            };
            if frames < min_vframes {
                return false;
            }
        }
        true
    }

    fn matches_event(&self, event: &Value) -> bool {
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            return false;
        };
        if let Some(want_call) = self.call_id.as_deref() {
            let ev_call = event
                .get("callId")
                .and_then(Value::as_str)
                .or_else(|| event.pointer("/call/callId").and_then(Value::as_str))
                .or_else(|| event.pointer("/offer/callId").and_then(Value::as_str));
            if ev_call != Some(want_call) {
                return false;
            }
        }
        if !self.events.is_empty() && !self.events.iter().any(|e| e == kind) {
            return false;
        }
        if !self.states.is_empty() {
            if kind != "call.state" {
                return false;
            }
            let Some(state) = event.pointer("/call/state").and_then(Value::as_str) else {
                return false;
            };
            if !self.states.iter().any(|s| s == state) {
                return false;
            }
        }
        if !self.peer_statuses.is_empty() {
            if kind != "call.peer_status" {
                return false;
            }
            let Some(status_kind) = event.pointer("/status/kind").and_then(Value::as_str) else {
                return false;
            };
            if !self.peer_statuses.iter().any(|s| s == status_kind) {
                return false;
            }
        }
        if self.control_kind.is_some() || self.control_value.is_some() {
            if kind != "call.control" {
                return false;
            }
            let ev_ctrl_kind = event.pointer("/control/kind").and_then(Value::as_str);
            if let Some(want) = self.control_kind.as_deref() {
                if ev_ctrl_kind != Some(want) {
                    return false;
                }
            }
            if let Some(want_val) = self.control_value {
                let actual = match ev_ctrl_kind {
                    Some("microphone") => event.pointer("/control/muted").and_then(Value::as_bool),
                    Some("camera") => event.pointer("/control/enabled").and_then(Value::as_bool),
                    _ => None,
                };
                if actual != Some(want_val) {
                    return false;
                }
            }
        }
        if self.membership.is_some()
            || self.participant_status.is_some()
            || self.mic.is_some()
            || self.camera.is_some()
        {
            if kind != "participant.updated" {
                return false;
            }
            if let Some(want) = self.membership.as_deref() {
                if event
                    .pointer("/participant/membership")
                    .and_then(Value::as_str)
                    != Some(want)
                {
                    return false;
                }
            }
            if let Some(want) = self.participant_status.as_deref() {
                if event
                    .pointer("/participant/status/kind")
                    .and_then(Value::as_str)
                    != Some(want)
                {
                    return false;
                }
            }
            if let Some(want) = self.mic {
                if event
                    .pointer("/participant/microphoneEnabled")
                    .and_then(Value::as_bool)
                    != Some(want)
                {
                    return false;
                }
            }
            if let Some(want) = self.camera {
                if event
                    .pointer("/participant/cameraEnabled")
                    .and_then(Value::as_bool)
                    != Some(want)
                {
                    return false;
                }
            }
        }
        if let Some(want_participant) = self.participant.as_deref() {
            let matched = match kind {
                "participant.updated" => {
                    event
                        .pointer("/participant/participantId")
                        .and_then(Value::as_str)
                        == Some(want_participant)
                        || event
                            .pointer("/participant/contactId")
                            .and_then(Value::as_str)
                            == Some(want_participant)
                }
                "call.control" | "call.peer_status" => {
                    event.get("participantId").and_then(Value::as_str) == Some(want_participant)
                }
                _ => false,
            };
            if !matched {
                return false;
            }
        }
        if let Some(want_group) = self.group.as_deref() {
            if kind != "conference.invitations" {
                return false;
            }
            let Some(list) = event.get("invitations").and_then(Value::as_array) else {
                return false;
            };
            if !list
                .iter()
                .any(|inv| inv.get("groupId").and_then(Value::as_str) == Some(want_group))
            {
                return false;
            }
        }
        true
    }
}

/// Entrypoint for daemon-backed session commands (`start`, `run`).
pub(crate) async fn run_with_daemon(
    remote: &Remote,
    spawn: &SessionSpawnContext,
    command: SessionCommand,
    json: bool,
    parent: Option<ParentWatch>,
) -> Result<()> {
    match command {
        SessionCommand::Start { options } => start_detached(spawn, options, json).await,
        SessionCommand::Run {
            options,
            stdio,
            no_ipc,
            exit_with_parent,
        } => {
            let parent = if exit_with_parent {
                parent.or_else(|| ParentWatch::new().ok())
            } else {
                None
            };
            run_foreground(remote, options, stdio, no_ipc, parent).await
        }
        other => run_local(other, json).await,
    }
}

/// Entrypoint for local-IPC session commands that require no daemon flags or token.
pub(crate) async fn run_local(command: SessionCommand, json: bool) -> Result<()> {
    let output = Output::new(json);
    match command {
        SessionCommand::List { dir } => {
            let root = dir.unwrap_or_else(default_sessions_root);
            let sessions = list_sessions(&root).await?;
            output.print(&json!({ "directory": root, "sessions": sessions }))
        }
        SessionCommand::Stop {
            name,
            dir,
            no_hangup,
            timeout: wait_secs,
        } => {
            let session_dir = resolve_session_dir(&name, dir.as_deref())?;
            let result =
                stop_session(&session_dir, !no_hangup, Duration::from_secs(wait_secs)).await?;
            output.print(&result)
        }
        SessionCommand::Events {
            target,
            after,
            limit,
            follow,
        } => {
            let session_dir = resolve_session_dir(&target.session, target.dir.as_deref())?;
            if follow {
                ipc_follow_events(&session_dir, after).await
            } else {
                let resp = ipc_call_dir(
                    &session_dir,
                    json!({ "op": "events", "after": after, "limit": limit }),
                    Duration::from_secs(15),
                )
                .await?;
                if json {
                    output.print(&resp)
                } else {
                    if let Some(items) = resp["events"].as_array() {
                        for item in items {
                            println!("{}", serde_json::to_string(item)?);
                        }
                    }
                    Ok(())
                }
            }
        }
        SessionCommand::Wait(args) => {
            let wait_secs = args.timeout.max(1);
            let mut body = serde_json::to_value(&*args)?;
            body["op"] = json!("wait");
            let resp = ipc_call(
                &args.target,
                body,
                Duration::from_secs(wait_secs.saturating_add(10)),
            )
            .await?;
            output.print(&resp)
        }
        SessionCommand::Conference { command: None } | SessionCommand::Record { command: None } => {
            bail!("choose a subcommand")
        }
        SessionCommand::Start { .. } | SessionCommand::Run { .. } => {
            bail!("internal error: daemon-backed session command reached local handler")
        }
        forwarded => {
            let (target, request, max_wait) = local_commands::forwarded_request(forwarded);
            let resp = ipc_call(&target, request, max_wait).await?;
            output.print(&resp)
        }
    }
}

// ---------------------------------------------------------------------------
// Session directory, metadata, and process management
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionMetadata {
    name: String,
    pid: u32,
    start_ticks: Option<String>,
    executable: Option<PathBuf>,
    account: String,
    endpoint: String,
    started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ipc_socket: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ipc_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ipc_secret: Option<String>,
}

fn validate_session_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "session name must be 1..=64 ASCII letters, digits, '-' or '_'"
    );
    Ok(())
}

fn default_sessions_root() -> PathBuf {
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        let path = PathBuf::from(runtime);
        if path.is_absolute() && path.is_dir() {
            return path.join("agent-wechat").join("call-sessions");
        }
    }
    std::env::temp_dir()
        .join(format!("agent-wechat-{}", wechat_platform::user_key()))
        .join("call-sessions")
}

fn resolve_session_dir(name: &str, explicit_dir: Option<&Path>) -> Result<PathBuf> {
    if let Some(dir) = explicit_dir {
        ensure!(
            !dir.as_os_str().is_empty(),
            "session directory cannot be empty"
        );
        return Ok(dir.to_path_buf());
    }
    validate_session_name(name)?;
    Ok(default_sessions_root().join(name))
}

fn resolve_client_path(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path
    }
}

fn resolve_audio_spec_path(raw: String) -> String {
    let Some(rest) = raw.strip_prefix("file:") else {
        return raw;
    };
    let (path_part, suffix) = if let Some(prefix) = rest.strip_suffix(":loop") {
        (prefix, ":loop")
    } else if let Some(prefix) = rest.strip_suffix(":once") {
        (prefix, ":once")
    } else {
        (rest, "")
    };
    if path_part.is_empty() {
        return raw;
    }
    let resolved = resolve_client_path(PathBuf::from(path_part));
    format!("file:{}{suffix}", resolved.display())
}

fn resolve_video_spec_path(raw: String) -> String {
    let Some(rest) = raw.strip_prefix("file:") else {
        return raw;
    };
    if rest.is_empty() {
        return raw;
    }
    let resolved = resolve_client_path(PathBuf::from(rest));
    format!("file:{}", resolved.display())
}

fn ensure_private_dir_exact(dir: &Path) -> Result<()> {
    if dir.exists() {
        ensure!(
            dir.is_dir() && wechat_platform::owned_path(dir)?,
            "session directory must be an owned directory and not a link: {}",
            dir.display()
        );
        wechat_platform::protect_path(dir, true)?;
    } else {
        wechat_platform::private_dir(dir)?;
    }
    Ok(())
}

fn ensure_private_session_dir(dir: &Path) -> Result<()> {
    // When creating under our default temp_dir fallback, validate ownership and
    // private permissions on each managed ancestor directory, not just the leaf.
    let default_root = default_sessions_root();
    if dir.starts_with(&default_root) {
        if let Some(root_parent) = default_root.parent() {
            ensure_private_dir_exact(root_parent)?;
        }
        ensure_private_dir_exact(&default_root)?;
    }
    ensure_private_dir_exact(dir)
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

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn new(path: Option<PathBuf>) -> Self {
        Self(path)
    }

    fn path(&self) -> Option<&PathBuf> {
        self.0.as_ref()
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn read_private_tail(path: &Path, max_lines: usize) -> String {
    let Ok(file) = wechat_platform::OpenOptions::new()
        .read(true)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(path)
    else {
        return String::new();
    };
    if !file.metadata().is_ok_and(|m| m.is_file())
        || !wechat_platform::private_file(&file).unwrap_or(false)
    {
        return String::new();
    }
    let mut text = String::new();
    let _ = std::io::Read::take(file, 64 * 1024).read_to_string(&mut text);
    text.lines()
        .rev()
        .take(max_lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n")
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = wechat_platform::private_tempfile_in(parent, ".wx-session-")?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)
        .map_err(|e| anyhow!("failed to persist {}: {}", path.display(), e.error))?;
    Ok(())
}

fn read_metadata(dir: &Path) -> Result<Option<SessionMetadata>> {
    let path = dir.join("session.json");
    if !path.exists() {
        return Ok(None);
    }
    let bytes = crate::private_input(&path, 32 * 1024)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn session_process_alive(meta: &SessionMetadata) -> bool {
    match (
        wechat_platform::process_identity(meta.pid),
        &meta.start_ticks,
        &meta.executable,
    ) {
        (Some((created, exe)), Some(want_ticks), Some(want_exe)) => {
            &created == want_ticks && &exe == want_exe
        }
        _ => false,
    }
}

async fn start_detached(
    spawn: &SessionSpawnContext,
    mut options: SessionRunOptions,
    json: bool,
) -> Result<()> {
    options.audio = resolve_audio_spec_path(options.audio);
    options.video = resolve_video_spec_path(options.video);
    options.record_dir = options.record_dir.map(resolve_client_path);
    options.dir = options.dir.map(resolve_client_path);

    // Validate specs eagerly before spawning so invalid args fail fast and clearly.
    AudioSourceSpec::parse(&options.audio)?;
    AudioSinkSpec::parse(&options.output)?;
    CameraSource::parse(&options.video)?;
    let session_dir = resolve_session_dir(&options.name, options.dir.as_deref())?;
    ensure_private_session_dir(&session_dir)?;

    let start_lock = local_commands::lock_session_start(&options.name, &session_dir)?;

    // Refuse starting a duplicate if an active session already owns this directory.
    if let Ok(Some(existing)) = read_metadata(&session_dir) {
        if session_process_alive(&existing)
            && ipc_call_dir(
                &session_dir,
                json!({ "op": "status" }),
                Duration::from_secs(2),
            )
            .await
            .is_ok()
        {
            bail!(
                "call session {:?} is already running (pid {}); stop it first or pass --name",
                existing.name,
                existing.pid
            );
        }
    }

    let log_path = session_dir.join("session.log");
    let log_file = local_commands::open_session_log(&log_path)?;

    let ephemeral_token_guard =
        TempFileGuard::new(if let Some(secret) = spawn.ephemeral_token.as_deref() {
            let path = session_dir.join("auth.token");
            write_private_file(&path, format!("{secret}\n").as_bytes())?;
            Some(path)
        } else {
            None
        });

    let token_file = ephemeral_token_guard
        .path()
        .or(spawn.token_file.as_ref())
        .context("API token file is unavailable for detached call session")?;

    let executable = std::fs::canonicalize(std::env::current_exe()?)?;
    let mut cmd =
        local_commands::session_run_command(spawn, &options, &session_dir, token_file, &executable);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(log_file.try_clone()?))
        .stderr(Stdio::from(log_file));
    wechat_platform::detach(&mut cmd);

    let mut child = cmd.spawn().context("cannot launch call session process")?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let wait_for_ready = options.ready;
    let startup = local_commands::wait_for_session_startup(
        &mut child,
        &log_path,
        &session_dir,
        wait_for_ready,
        deadline,
    )
    .await;

    drop(ephemeral_token_guard);
    drop(start_lock);

    match startup {
        Ok(status) => Output::new(json).print(&status),
        Err(error) => {
            local_commands::stop_failed_session(&mut child).await?;
            Err(error)
        }
    }
}

async fn list_sessions(root: &Path) -> Result<Vec<Value>> {
    let mut items = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return Ok(items);
    };
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            dirs.push(path);
        }
    }
    dirs.sort();
    for dir in dirs {
        let Ok(Some(meta)) = read_metadata(&dir) else {
            continue;
        };
        let alive = session_process_alive(&meta);
        if alive {
            if let Ok(status) =
                ipc_call_dir(&dir, json!({ "op": "status" }), Duration::from_millis(500)).await
            {
                items.push(json!({
                    "name": meta.name,
                    "state": "running",
                    "pid": meta.pid,
                    "dir": dir,
                    "account": meta.account,
                    "endpoint": meta.endpoint,
                    "ready": status["session"]["ready"],
                    "callState": status["call"]["state"],
                    "callId": status["call"]["callId"],
                }));
                continue;
            }
        }
        items.push(json!({
            "name": meta.name,
            "state": if alive { "unresponsive" } else { "stopped" },
            "pid": meta.pid,
            "dir": dir,
            "account": meta.account,
            "endpoint": meta.endpoint,
        }));
    }
    Ok(items)
}

async fn stop_session(session_dir: &Path, hangup: bool, wait_timeout: Duration) -> Result<Value> {
    let Some(meta) = read_metadata(session_dir)? else {
        return Ok(json!({ "state": "stopped", "dir": session_dir, "wasRunning": false }));
    };
    if !session_process_alive(&meta) {
        let _ = fs::remove_file(session_dir.join("session.json"));
        if let Some(sock) = &meta.ipc_socket {
            let _ = fs::remove_file(sock);
        }
        let _ = fs::remove_file(session_dir.join("control.sock"));
        let _ = fs::remove_file(session_dir.join("s.sock"));
        return Ok(json!({
            "name": meta.name,
            "state": "stopped",
            "dir": session_dir,
            "wasRunning": false,
        }));
    }
    let deadline = Instant::now() + wait_timeout;
    let ipc_wait = wait_timeout
        .saturating_sub(Duration::from_secs(2))
        .max(Duration::from_secs(1));
    let reply = ipc_call_dir(
        session_dir,
        json!({ "op": "stop", "hangup": hangup }),
        ipc_wait,
    )
    .await
    .ok();
    let mut signaled = false;
    while session_process_alive(&meta) {
        if Instant::now() >= deadline {
            bail!(
                "call session {:?} (pid {}) did not exit within {}s",
                meta.name,
                meta.pid,
                wait_timeout.as_secs()
            );
        }
        if reply.is_none() && !signaled {
            signaled = true;
            #[cfg(unix)]
            unsafe {
                libc::kill(meta.pid as i32, libc::SIGTERM);
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(json!({
        "name": meta.name,
        "pid": meta.pid,
        "dir": session_dir,
        "state": "stopped",
        "wasRunning": true,
        "recording": reply.as_ref().and_then(|v| v.get("recording")).cloned(),
    }))
}

// ---------------------------------------------------------------------------
// Local IPC client helpers
// ---------------------------------------------------------------------------

async fn ipc_call(target: &SessionTargetArgs, request: Value, max_wait: Duration) -> Result<Value> {
    let dir = resolve_session_dir(&target.session, target.dir.as_deref())?;
    ipc_call_dir(&dir, request, max_wait).await
}

async fn ipc_call_dir(session_dir: &Path, mut request: Value, max_wait: Duration) -> Result<Value> {
    let meta = read_metadata(session_dir)?.with_context(|| {
        format!(
            "call session not running (missing {})",
            session_dir.join("session.json").display()
        )
    })?;
    if let Some(secret) = meta.ipc_secret.as_deref() {
        request["secret"] = Value::String(secret.to_owned());
    }
    let line = format!("{}\n", serde_json::to_string(&request)?);
    let response_line = timeout(max_wait, ipc_roundtrip(session_dir, &meta, &line))
        .await
        .context("call session IPC request timed out")??;
    let envelope: Value =
        serde_json::from_str(&response_line).context("invalid call session IPC reply")?;
    if envelope["ok"].as_bool() == Some(true) {
        Ok(envelope["result"].clone())
    } else {
        let code = envelope["code"].as_str().unwrap_or("session_error");
        let message = envelope["error"]
            .as_str()
            .unwrap_or("call session request failed");
        let exit = match code {
            "wait_timeout" => 3,
            "invalid_arguments" => 2,
            _ => 9,
        };
        Err(failure(exit, code, message))
    }
}

async fn ipc_follow_events(session_dir: &Path, after: u64) -> Result<()> {
    let meta = read_metadata(session_dir)?.with_context(|| {
        format!(
            "call session not running (missing {})",
            session_dir.join("session.json").display()
        )
    })?;
    let mut request = json!({ "op": "events.follow", "after": after });
    if let Some(secret) = meta.ipc_secret.as_deref() {
        request["secret"] = Value::String(secret.to_owned());
    }
    let payload = format!("{}\n", serde_json::to_string(&request)?);
    #[cfg(unix)]
    {
        let sock = meta
            .ipc_socket
            .clone()
            .unwrap_or_else(|| session_dir.join("control.sock"));
        let stream = tokio::net::UnixStream::connect(&sock)
            .await
            .with_context(|| format!("cannot connect to call session {}", sock.display()))?;
        let (reader, mut writer) = stream.into_split();
        writer.write_all(payload.as_bytes()).await?;
        writer.flush().await?;
        let mut lines = BufReader::new(reader).lines();
        let res = loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break Ok(()),
                line = lines.next_line() => {
                    let Some(line) = line? else { break Ok(()); };
                    println!("{line}");
                }
            }
        };
        drop(writer);
        res
    }
    #[cfg(windows)]
    {
        let port = meta.ipc_port.context("missing session IPC port")?;
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        let (reader, mut writer) = stream.into_split();
        writer.write_all(payload.as_bytes()).await?;
        writer.flush().await?;
        let mut lines = BufReader::new(reader).lines();
        let res = loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break Ok(()),
                line = lines.next_line() => {
                    let Some(line) = line? else { break Ok(()); };
                    println!("{line}");
                }
            }
        };
        drop(writer);
        res
    }
}

async fn ipc_roundtrip(
    session_dir: &Path,
    meta: &SessionMetadata,
    payload: &str,
) -> Result<String> {
    #[cfg(unix)]
    {
        let sock = meta
            .ipc_socket
            .clone()
            .unwrap_or_else(|| session_dir.join("control.sock"));
        let stream = tokio::net::UnixStream::connect(&sock)
            .await
            .with_context(|| format!("cannot connect to call session {}", sock.display()))?;
        let (reader, mut writer) = stream.into_split();
        writer.write_all(payload.as_bytes()).await?;
        writer.flush().await?;
        let mut lines = BufReader::new(reader).lines();
        let res = lines
            .next_line()
            .await?
            .context("call session closed IPC connection without a reply");
        drop(writer);
        res
    }
    #[cfg(windows)]
    {
        let _ = session_dir;
        let port = meta.ipc_port.context("missing session IPC port")?;
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        let (reader, mut writer) = stream.into_split();
        writer.write_all(payload.as_bytes()).await?;
        writer.flush().await?;
        let mut lines = BufReader::new(reader).lines();
        let res = lines
            .next_line()
            .await?
            .context("call session closed IPC connection without a reply");
        drop(writer);
        res
    }
}

// ---------------------------------------------------------------------------
// Foreground session engine & event bus
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StdioPriority {
    Stats,
    Event,
    Reply,
}

struct StdioOutbound {
    line: String,
    priority: StdioPriority,
}

struct StdioQueueInner {
    queue: VecDeque<StdioOutbound>,
    closed: bool,
}

/// Bounded outbound NDJSON queue for `--stdio` mode that drops periodic `media.stats`
/// before lifecycle events or command replies when the parent falls behind.
struct StdioQueue {
    cap: usize,
    inner: Mutex<StdioQueueInner>,
    notify: Notify,
}

impl StdioQueue {
    fn new(cap: usize) -> Arc<Self> {
        Arc::new(Self {
            cap: cap.max(1),
            inner: Mutex::new(StdioQueueInner {
                queue: VecDeque::with_capacity(cap.min(64)),
                closed: false,
            }),
            notify: Notify::new(),
        })
    }

    fn push(&self, line: String, priority: StdioPriority) {
        let mut guard = self.inner.lock().expect("stdio queue lock");
        if guard.closed {
            return;
        }
        if guard.queue.len() >= self.cap {
            match priority {
                StdioPriority::Stats => {
                    if let Some(pos) = guard
                        .queue
                        .iter()
                        .position(|item| item.priority == StdioPriority::Stats)
                    {
                        guard.queue.remove(pos);
                    } else {
                        return;
                    }
                }
                StdioPriority::Event => {
                    if let Some(pos) = guard
                        .queue
                        .iter()
                        .position(|item| item.priority == StdioPriority::Stats)
                    {
                        guard.queue.remove(pos);
                    } else if let Some(pos) = guard
                        .queue
                        .iter()
                        .position(|item| item.priority == StdioPriority::Event)
                    {
                        guard.queue.remove(pos);
                    } else {
                        return;
                    }
                }
                StdioPriority::Reply => {
                    if let Some(pos) = guard
                        .queue
                        .iter()
                        .position(|item| item.priority == StdioPriority::Stats)
                    {
                        guard.queue.remove(pos);
                    } else if let Some(pos) = guard
                        .queue
                        .iter()
                        .position(|item| item.priority == StdioPriority::Event)
                    {
                        guard.queue.remove(pos);
                    } else if guard.queue.len() >= self.cap.saturating_mul(2) {
                        guard.queue.pop_front();
                    }
                }
            }
        }
        guard.queue.push_back(StdioOutbound { line, priority });
        drop(guard);
        self.notify.notify_one();
    }

    fn close(&self) {
        let mut guard = self.inner.lock().expect("stdio queue lock");
        guard.closed = true;
        drop(guard);
        self.notify.notify_waiters();
    }

    async fn pop_wait(&self) -> Option<String> {
        loop {
            let notified = self.notify.notified();
            {
                let mut guard = self.inner.lock().expect("stdio queue lock");
                if let Some(item) = guard.queue.pop_front() {
                    return Some(item.line);
                }
                if guard.closed {
                    return None;
                }
            }
            notified.await;
        }
    }
}

fn open_event_log(path: &Path) -> Result<BufWriter<File>> {
    let file = wechat_platform::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(path)?;
    ensure!(
        file.metadata()?.is_file() && wechat_platform::private_file(&file)?,
        "session event log must be a private owned regular file"
    );
    Ok(BufWriter::new(file))
}

struct EventBusState {
    seq: u64,
    ring: VecDeque<Value>,
    log_path: Option<PathBuf>,
    log_file: Option<BufWriter<File>>,
    log_bytes: u64,
    max_log_bytes: u64,
}

struct WaiterGuard {
    bus: Arc<SharedEventBus>,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        self.bus.active_waiters.fetch_sub(1, Ordering::AcqRel);
        self.bus.touch_activity();
    }
}

struct SharedEventBus {
    inner: Mutex<EventBusState>,
    tx: broadcast::Sender<Value>,
    media_watch: watch::Sender<Option<(String, MediaInspectionReport)>>,
    stdio_queue: Option<Arc<StdioQueue>>,
    started_at: Instant,
    last_activity_ms: AtomicU64,
    active_waiters: AtomicUsize,
}

impl SharedEventBus {
    fn new(log_path: Option<&Path>, stdio_queue: Option<Arc<StdioQueue>>) -> Result<Arc<Self>> {
        Self::with_max_log_bytes(log_path, stdio_queue, MAX_EVENT_LOG_BYTES)
    }

    fn with_max_log_bytes(
        log_path: Option<&Path>,
        stdio_queue: Option<Arc<StdioQueue>>,
        max_log_bytes: u64,
    ) -> Result<Arc<Self>> {
        let log_file = match log_path {
            Some(path) => Some(open_event_log(path)?),
            None => None,
        };
        let (tx, _) = broadcast::channel(512);
        let (media_watch, _) = watch::channel(None);
        Ok(Arc::new(Self {
            inner: Mutex::new(EventBusState {
                seq: 0,
                ring: VecDeque::with_capacity(256),
                log_path: log_path.map(Path::to_path_buf),
                log_file,
                log_bytes: 0,
                max_log_bytes: max_log_bytes.max(1),
            }),
            tx,
            media_watch,
            stdio_queue,
            started_at: Instant::now(),
            last_activity_ms: AtomicU64::new(0),
            active_waiters: AtomicUsize::new(0),
        }))
    }

    fn touch_activity(&self) {
        let ms = Instant::now()
            .saturating_duration_since(self.started_at)
            .as_millis()
            .min(u128::from(u64::MAX)) as u64;
        self.last_activity_ms.store(ms, Ordering::Release);
    }

    fn idle_for(&self, now: Instant) -> Duration {
        let now_ms = now
            .saturating_duration_since(self.started_at)
            .as_millis()
            .min(u128::from(u64::MAX)) as u64;
        let last_ms = self.last_activity_ms.load(Ordering::Acquire);
        Duration::from_millis(now_ms.saturating_sub(last_ms))
    }

    fn has_active_waiters(&self) -> bool {
        self.active_waiters.load(Ordering::Acquire) > 0
    }

    fn enter_waiter(self: &Arc<Self>) -> WaiterGuard {
        self.active_waiters.fetch_add(1, Ordering::AcqRel);
        self.touch_activity();
        WaiterGuard { bus: self.clone() }
    }

    fn current_seq(&self) -> u64 {
        self.inner.lock().map(|g| g.seq).unwrap_or(0)
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.tx.subscribe()
    }

    fn subscribe_media(&self) -> watch::Receiver<Option<(String, MediaInspectionReport)>> {
        self.media_watch.subscribe()
    }

    fn publish_media(&self, report: Option<(String, MediaInspectionReport)>) {
        let _ = self.media_watch.send(report);
    }

    fn events_after(&self, after: u64, limit: usize) -> Vec<Value> {
        let Ok(guard) = self.inner.lock() else {
            return Vec::new();
        };
        guard
            .ring
            .iter()
            .filter(|ev| ev["seq"].as_u64().is_some_and(|s| s > after))
            .take(limit)
            .cloned()
            .collect()
    }

    fn emit(&self, mut payload: Value) -> u64 {
        let ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let is_stats = payload.get("type").and_then(Value::as_str) == Some("media.stats");
        let (seq, serialized) = {
            let mut guard = self.inner.lock().expect("event bus lock");
            guard.seq += 1;
            let seq = guard.seq;
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("seq".into(), json!(seq));
                obj.insert("ts".into(), json!(ts));
                obj.remove("ownerToken");
            }
            let line = serde_json::to_string(&payload).unwrap_or_default();
            let line_bytes = (line.len() + 1) as u64;
            if guard.log_file.is_some()
                && guard.log_bytes > 0
                && guard.log_bytes.saturating_add(line_bytes) > guard.max_log_bytes
            {
                if let Some(mut old) = guard.log_file.take() {
                    let _ = old.flush();
                }
                if let Some(path) = guard.log_path.clone() {
                    let rotated = path.with_extension("jsonl.1");
                    let _ = fs::rename(&path, &rotated);
                    guard.log_file = open_event_log(&path).ok();
                    guard.log_bytes = 0;
                }
            }
            if let Some(file) = guard.log_file.as_mut() {
                if writeln!(file, "{line}").is_ok() {
                    let _ = file.flush();
                    guard.log_bytes = guard.log_bytes.saturating_add(line_bytes);
                }
            }
            if guard.ring.len() >= EVENT_BUFFER_CAP {
                guard.ring.pop_front();
            }
            guard.ring.push_back(payload.clone());
            (seq, line)
        };
        let _ = self.tx.send(payload);
        if let Some(queue) = &self.stdio_queue {
            let prio = if is_stats {
                StdioPriority::Stats
            } else {
                StdioPriority::Event
            };
            queue.push(serialized, prio);
        }
        seq
    }

    fn emit_call_event(&self, event: &CallEvent) -> u64 {
        let raw = event_json(event).unwrap_or_else(|_| "{}".into());
        let value: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
        self.emit(value)
    }
}

struct InFlightRecording {
    call_id: String,
    dir: PathBuf,
    stop_waiters: Vec<(u64, oneshot::Sender<Result<Value>>)>,
    end_waiters: Vec<(bool, oneshot::Sender<Result<Value>>)>,
}

struct FinishedRecording {
    id: u64,
    call_id: String,
    result: Result<RecordingReport>,
}

struct RecordingJobs {
    next_id: u64,
    in_flight: HashMap<u64, InFlightRecording>,
    done_tx: mpsc::UnboundedSender<FinishedRecording>,
}

impl RecordingJobs {
    fn new() -> (Self, mpsc::UnboundedReceiver<FinishedRecording>) {
        let (done_tx, done_rx) = mpsc::unbounded_channel();
        (
            Self {
                next_id: 1,
                in_flight: HashMap::new(),
                done_tx,
            },
            done_rx,
        )
    }

    fn is_empty(&self) -> bool {
        self.in_flight.is_empty()
    }

    fn dir_in_use(&self, dir: &Path) -> bool {
        self.in_flight.values().any(|job| job.dir == dir)
    }

    fn next_auto_dir(&mut self, root: &Path, call_id: &str) -> PathBuf {
        let seq = self.next_id;
        self.next_id += 1;
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
        root.join(format!(
            "{stamp}-{seq}-{}",
            wechat_call_client::inspect::sanitize_filename_part(call_id)
        ))
    }

    fn latest_for_call_mut(&mut self, call_id: &str) -> Option<&mut InFlightRecording> {
        self.in_flight
            .iter_mut()
            .filter(|(_, job)| job.call_id == call_id)
            .max_by_key(|(&id, _)| id)
            .map(|(_, job)| job)
    }

    fn latest_any_mut(&mut self) -> Option<&mut InFlightRecording> {
        self.in_flight
            .iter_mut()
            .max_by_key(|(&id, _)| id)
            .map(|(_, job)| job)
    }

    fn spawn(
        &mut self,
        call_id: String,
        recorder: CallRecorder,
        stop_waiters: Vec<(u64, oneshot::Sender<Result<Value>>)>,
        end_waiters: Vec<(bool, oneshot::Sender<Result<Value>>)>,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let dir = recorder.dir().to_path_buf();
        self.in_flight.insert(
            id,
            InFlightRecording {
                call_id: call_id.clone(),
                dir,
                stop_waiters,
                end_waiters,
            },
        );
        let tx = self.done_tx.clone();
        tokio::task::spawn_blocking(move || {
            let result = recorder.finish();
            let _ = tx.send(FinishedRecording {
                id,
                call_id,
                result,
            });
        });
        id
    }

    fn complete(
        &mut self,
        finished: FinishedRecording,
        active_call: &mut Option<ActiveSessionCall>,
        bus: &Arc<SharedEventBus>,
        last_recording: &mut Option<RecordingReport>,
    ) {
        let Some(job) = self.in_flight.remove(&finished.id) else {
            return;
        };
        match finished.result {
            Ok(report) => {
                if let Some(call) = active_call
                    .as_mut()
                    .filter(|c| c.call_id == finished.call_id)
                {
                    call.inspector.record_finished_report(report.clone());
                }
                *last_recording = Some(report.clone());
                bus.emit(json!({
                    "type": "recording.stopped",
                    "callId": finished.call_id,
                    "recording": report,
                }));
                for (before_seq, reply) in job.stop_waiters {
                    let _ = reply.send(Ok(json!({
                        "callId": finished.call_id,
                        "recording": report,
                        "eventSeq": before_seq,
                    })));
                }
                let seq = bus.current_seq();
                for (ended, waiter) in job.end_waiters {
                    let _ = waiter.send(Ok(json!({
                        "callId": finished.call_id,
                        "hadCall": true,
                        "ended": ended,
                        "eventSeq": seq,
                        "recording": report,
                    })));
                }
            }
            Err(err) => {
                let msg = format!("recording finish failed: {err}");
                bus.emit(json!({
                    "type": "session.error",
                    "message": msg,
                }));
                for (_, reply) in job.stop_waiters {
                    let _ = reply.send(Err(anyhow!("{msg}")));
                }
                let seq = bus.current_seq();
                for (ended, waiter) in job.end_waiters {
                    let _ = waiter.send(Ok(json!({
                        "callId": finished.call_id,
                        "hadCall": true,
                        "ended": ended,
                        "eventSeq": seq,
                        "recording": Value::Null,
                    })));
                }
            }
        }
    }

    fn fail_remaining(&mut self, bus: &Arc<SharedEventBus>, reason: &str) {
        let seq = bus.current_seq();
        for (_, job) in self.in_flight.drain() {
            for (_, reply) in job.stop_waiters {
                let _ = reply.send(Err(anyhow!("{reason}")));
            }
            for (ended, waiter) in job.end_waiters {
                let _ = waiter.send(Ok(json!({
                    "callId": job.call_id,
                    "hadCall": true,
                    "ended": ended,
                    "eventSeq": seq,
                    "recording": Value::Null,
                })));
            }
        }
    }
}

struct EngineCommand {
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
    flushed: Option<oneshot::Receiver<()>>,
}

struct ActiveSessionCall {
    call_id: String,
    owner_token: String,
    is_conference: bool,
    video_allowed: bool,
    muted: bool,
    camera_enabled: bool,
    media: Option<MediaClient>,
    video_capture: Option<LocalVideoCapture>,
    media_closed_at: Option<Instant>,
    media_closed_err: Option<String>,
    media_attach_failed: bool,
    inspector: CallMediaInspector,
    last_snapshot_at: Instant,
    stopping: bool,
    pending_hangup: bool,
    hangup_started_at: Option<Instant>,
    end_waiters: Vec<oneshot::Sender<Result<Value>>>,
}

enum PendingKind {
    Ready {
        scope: Option<CallReadyScope>,
        initial: bool,
        for_waiting_offer: bool,
        followup: Option<Box<StagedAction>>,
    },
    Dial {
        is_conference: bool,
        video_allowed: bool,
        muted: bool,
        camera_enabled: bool,
    },
    Answer {
        video_allowed: bool,
        muted: bool,
        camera_enabled: bool,
    },
    Reject,
    Hangup,
    Mute {
        old_muted: bool,
        new_muted: bool,
    },
    Camera {
        old_enabled: bool,
        new_enabled: bool,
    },
    Watch {
        enabled: bool,
        track: Option<u32>,
    },
    Invite,
    ClearAudio,
    ClearVideo,
}

enum StagedAction {
    Dial {
        contact: String,
        call_type: CallType,
        muted: bool,
        camera_enabled: bool,
    },
    ConferenceStart {
        group: String,
        invitees: Vec<String>,
        call_type: CallType,
        muted: bool,
        camera_enabled: bool,
    },
    ConferenceJoin {
        invitation: CallConferenceInvitation,
        muted: bool,
        camera_enabled: bool,
    },
    Answer {
        call_id: Option<String>,
        muted: bool,
        camera_off: bool,
    },
}

struct PendingRequest {
    kind: PendingKind,
    event_seq_before: u64,
    reply: Option<oneshot::Sender<Result<Value>>>,
    sent_at: Instant,
}

struct WaitingPendingOffer {
    call_id: String,
    muted: bool,
    camera_off: bool,
    event_seq_before: u64,
    reply: oneshot::Sender<Result<Value>>,
    deadline: Instant,
}

fn parse_receive_codec(raw: &str) -> Result<CallVideoCodec> {
    match raw {
        "jpeg" => Ok(CallVideoCodec::Jpeg),
        "h265" => Ok(CallVideoCodec::H265),
        "h264" => Ok(CallVideoCodec::H264),
        other => bail!("unsupported receive video codec {other:?}"),
    }
}

fn request_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn ipc_ok(id: Option<&Value>, result: Value) -> Value {
    let mut obj = json!({ "reply": true, "ok": true, "result": result });
    if let Some(id) = id {
        obj["id"] = id.clone();
    }
    obj
}

fn ipc_err(id: Option<&Value>, code: &str, message: impl Into<String>) -> Value {
    let mut obj = json!({
        "reply": true,
        "ok": false,
        "code": code,
        "error": message.into(),
    });
    if let Some(id) = id {
        obj["id"] = id.clone();
    }
    obj
}

async fn run_foreground(
    remote: &Remote,
    options: SessionRunOptions,
    stdio: bool,
    no_ipc: bool,
    parent: Option<ParentWatch>,
) -> Result<()> {
    let audio_source = AudioSourceSpec::parse(&options.audio)?;
    let audio_sink = AudioSinkSpec::parse(&options.output)?;
    let video_source = CameraSource::parse(&options.video)?;
    let receive_codec = parse_receive_codec(&options.receive_video_codec)?;

    let session_dir = resolve_session_dir(&options.name, options.dir.as_deref())?;
    ensure_private_session_dir(&session_dir)?;
    let lock_file = session_loop::lock_session_dir(&options.name, &session_dir)?;

    let (mut control, hello, audio_format) =
        session_loop::connect_control(remote, &session_dir).await?;
    let mut audio_io = CallAudioIo::open(audio_source, audio_sink, audio_format).await?;

    let (mut stdio_queue, mut stdio_writer_task) = session_loop::start_stdio_writer(stdio);
    let bus = SharedEventBus::new(Some(&session_dir.join("events.jsonl")), stdio_queue.clone())?;

    let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>(128);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    // Prepare local IPC listener unless disabled.
    let mut ipc = if no_ipc {
        session_loop::SessionIpc::default()
    } else {
        session_loop::start_ipc_listener(&session_dir, &bus, &cmd_tx, &shutdown_rx).await?
    };

    let account = remote.account()?.to_owned();
    let endpoint_str = remote.base.to_string();
    let pid = session_loop::write_session_metadata(
        &options.name,
        &session_dir,
        &account,
        &endpoint_str,
        &mut ipc,
    )?;

    bus.emit(json!({
        "type": "session.started",
        "name": options.name,
        "pid": pid,
        "dir": session_dir,
        "account": account,
        "endpoint": endpoint_str,
        "clientId": control.client_id,
        "audioSource": audio_io.input_spec().label(),
        "audioSink": audio_io.output_spec().label(),
        "videoSource": video_source.label(),
        "receiveVideoCodec": options.receive_video_codec,
    }));
    bus.emit_call_event(&hello);

    // Spawn stdin NDJSON command reader when `--stdio` is enabled.
    let mut stdio_task = stdio.then(|| {
        let out_queue = stdio_queue.clone().expect("stdio stdout queue");
        tokio::spawn(session_loop::stdio_reader(
            cmd_tx.clone(),
            bus.clone(),
            out_queue,
            shutdown_tx.clone(),
        ))
    });

    // Main session state.
    let (rec_jobs, rec_done_rx) = RecordingJobs::new();
    let mut state = session_loop::SessionState::new(options.ready, video_source, rec_jobs);
    let mut stop = session_loop::SessionStop::new();

    // If `--ready` was set at startup, advertise readiness right away.
    if options.ready {
        session_loop::advertise_initial_ready(
            &mut control,
            &bus,
            receive_codec,
            &mut state.pending,
        )
        .await?;
    }

    let mut wakeups = session_loop::SessionWakeups::new(
        cmd_rx,
        rec_done_rx,
        shutdown_rx,
        control.format.frame_ms,
    )?;

    let env = session_loop::SessionEnv {
        remote,
        options: &options,
        session_dir: &session_dir,
        account: &account,
        endpoint: &endpoint_str,
        receive_codec,
        audio_format,
        bus: &bus,
        parent: parent.as_ref(),
    };
    let loop_result = session_loop::run_session_loop(
        &env,
        &mut control,
        &mut audio_io,
        &mut state,
        &mut wakeups,
        &mut stop,
    )
    .await?;

    // Clean teardown: hang up active owned call if requested, drain background recordings, close sockets.
    session_loop::end_active_call(&mut control, &mut state, stop.hangup, &bus).await;
    session_loop::drain_recordings(&mut state, &mut wakeups.rec_done_rx, &bus).await;
    let final_recording = state.last_recording.clone();

    let _ = audio_io.stop().await;
    control.close().await;
    let reason = stop.reason.unwrap_or_else(|| "finished".into());
    bus.emit(json!({
        "type": "session.stopped",
        "reason": reason,
        "recording": final_recording,
    }));

    if let Some(reply) = stop.reply {
        let _ = reply.send(Ok(json!({
            "state": "stopped",
            "reason": reason,
            "eventSeq": bus.current_seq(),
            "recording": final_recording,
        })));
    }
    if let Some(flushed) = stop.flushed {
        let _ = timeout(Duration::from_secs(2), flushed).await;
    }

    let _ = shutdown_tx.send(true);
    if let Some(task) = ipc.task.take() {
        task.abort();
    }
    if let Some(task) = stdio_task.take() {
        task.abort();
    }
    if let Some(queue) = stdio_queue.take() {
        queue.close();
    }
    drop(bus);
    if let Some(writer) = stdio_writer_task.take() {
        let _ = timeout(Duration::from_secs(2), writer).await;
    }
    if let Some(sock) = ipc.socket_path {
        let _ = fs::remove_file(sock);
    }
    let _ = fs::remove_file(session_dir.join("session.json"));
    let _ = fs::remove_file(session_dir.join("auth.token"));
    drop(lock_file);

    loop_result
}

async fn next_active_media(active: &mut Option<ActiveSessionCall>) -> Result<Message> {
    match active.as_mut().and_then(|c| c.media.as_mut()) {
        Some(media) => media.next_message().await,
        None => std::future::pending().await,
    }
}

async fn start_session_video_capture(
    call: &mut ActiveSessionCall,
    source: &CameraSource,
    control: &mut Control,
    bus: &SharedEventBus,
) -> Result<()> {
    if !call.camera_enabled || !call.video_allowed || call.video_capture.is_some() {
        return Ok(());
    }
    let Some(media) = call.media.as_ref() else {
        return Ok(());
    };
    let Some(format) = media
        .video_send_track
        .as_ref()
        .and_then(CallTrack::video_format)
    else {
        call.camera_enabled = false;
        let _ = send_json(
            &mut control.socket,
            &CallCommand::Camera {
                request_id: request_id(),
                call_id: call.call_id.clone(),
                enabled: false,
            },
        )
        .await;
        bail!("outgoing video track unavailable");
    };
    let src = source.clone();
    let started = tokio::task::spawn_blocking(move || LocalVideoCapture::start(&src, format))
        .await
        .map_err(|err| anyhow!("camera worker panicked: {err}"))??;
    call.video_capture = Some(started);
    bus.emit(json!({
        "type": "media.video_capture_started",
        "callId": call.call_id,
        "source": source.label(),
        "codec": format.codec,
    }));
    Ok(())
}

// ---------------------------------------------------------------------------
// Command dispatch inside the foreground session actor
// ---------------------------------------------------------------------------

#[path = "calls_cli_session_commands.rs"]
mod commands;
#[path = "calls_cli_session_control.rs"]
mod control_events;
#[path = "calls_cli_session_ipc.rs"]
mod ipc_server;
#[path = "calls_cli_session_local.rs"]
mod local_commands;
#[path = "calls_cli_session_loop.rs"]
mod session_loop;
use control_events::handle_control_event;

struct CommandContext<'a> {
    options: &'a SessionRunOptions,
    session_dir: &'a Path,
    account: &'a str,
    endpoint: &'a str,
    receive_codec: CallVideoCodec,
    audio_format: AudioFormat,
    bus: &'a Arc<SharedEventBus>,
    control: &'a mut Control,
    audio_io: &'a mut CallAudioIo,
    current_video_source: &'a mut CameraSource,
    desired_ready: &'a mut bool,
    ready_scope: &'a mut Option<CallReadyScope>,
    startup_ready_error: &'a Option<String>,
    active_call: &'a mut Option<ActiveSessionCall>,
    pending: &'a mut HashMap<String, PendingRequest>,
    waiting_offer: &'a mut Option<WaitingPendingOffer>,
    last_media_report: &'a mut Option<MediaInspectionReport>,
    last_recording: &'a mut Option<RecordingReport>,
    rec_jobs: &'a mut RecordingJobs,
}

async fn handle_engine_command(
    ctx: CommandContext<'_>,
    request: Value,
    reply: oneshot::Sender<Result<Value>>,
) {
    let op = request.get("op").and_then(Value::as_str).unwrap_or("");
    let before_seq = ctx.bus.current_seq();
    match op {
        "status" => commands::report_status(ctx, reply, before_seq),
        "ready" => commands::set_ready(ctx, request, reply, before_seq).await,
        "dial" => commands::dial(ctx, request, reply, before_seq).await,
        "answer" => commands::answer(ctx, request, reply, before_seq).await,
        "reject" => commands::reject(ctx, request, reply, before_seq).await,
        "hangup" => commands::hangup(ctx, reply, before_seq).await,
        "conference.start" => commands::start_conference(ctx, request, reply, before_seq).await,
        "conference.join" => commands::join_conference(ctx, request, reply, before_seq).await,
        "conference.invite" => {
            commands::invite_to_conference(ctx, request, reply, before_seq).await
        }
        "mute" => commands::set_muted(ctx, request, reply, before_seq).await,
        "camera" => commands::set_camera(ctx, request, reply, before_seq).await,
        "watch" => commands::watch_video(ctx, request, reply, before_seq).await,
        "clear_audio" => commands::clear_audio(ctx, reply, before_seq).await,
        "clear_video" => commands::clear_video(ctx, reply, before_seq).await,
        "audio" => commands::set_audio_source(ctx, request, reply, before_seq).await,
        "video" => commands::set_video_source(ctx, request, reply, before_seq).await,
        "keyframe" => commands::request_keyframes(ctx, request, reply, before_seq).await,
        "snapshot" => commands::take_snapshots(ctx, request, reply, before_seq),
        "record.start" => commands::start_recording(ctx, request, reply, before_seq),
        "record.stop" => commands::stop_recording(ctx, reply, before_seq),
        other => {
            let _ = reply.send(Err(failure(
                2,
                "invalid_arguments",
                &format!("unknown session operation {other:?}"),
            )));
        }
    }
}

async fn apply_media_overrides(
    request: &Value,
    audio_io: &mut CallAudioIo,
    video_source: &mut CameraSource,
    format: AudioFormat,
) -> Result<()> {
    if let Some(raw_audio) = request.get("audio").and_then(Value::as_str) {
        let spec = AudioSourceSpec::parse(raw_audio)?;
        audio_io.set_input(spec, format).await?;
    }
    if let Some(raw_video) = request.get("videoSource").and_then(Value::as_str) {
        *video_source = CameraSource::parse(raw_video)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn submit_ready(
    control: &mut Control,
    pending: &mut HashMap<String, PendingRequest>,
    enable: bool,
    scope: CallReadyScope,
    receive_codec: CallVideoCodec,
    initial: bool,
    for_waiting_offer: bool,
    followup: Option<StagedAction>,
    event_seq_before: u64,
    reply: Option<oneshot::Sender<Result<Value>>>,
) -> Result<()> {
    let video_caps = if enable {
        let daemon_video =
            control.capabilities.direct_video || control.capabilities.conference_video;
        tokio::task::spawn_blocking(move || {
            client_video_capabilities_with_receive(daemon_video, None, Some(vec![receive_codec]))
        })
        .await
        .context("video capability probe failed")?
    } else {
        None
    };
    let rid = request_id();
    let format = control.format;
    let res = send_json(
        &mut control.socket,
        &CallCommand::Ready {
            request_id: rid.clone(),
            ready: enable,
            format,
            scope: Some(scope.clone()),
            video: video_caps,
        },
    )
    .await;
    match res {
        Ok(()) => {
            pending.insert(
                rid,
                PendingRequest {
                    kind: PendingKind::Ready {
                        scope: enable.then_some(scope),
                        initial,
                        for_waiting_offer,
                        followup: followup.map(Box::new),
                    },
                    event_seq_before,
                    reply,
                    sent_at: Instant::now(),
                },
            );
            Ok(())
        }
        Err(err) => {
            if let Some(r) = reply {
                let _ = r.send(Err(anyhow!("{err:#}")));
            }
            Err(err)
        }
    }
}

fn ready_scope_covers(current: Option<&CallReadyScope>, needed: &CallReadyScope) -> bool {
    match current {
        Some(CallReadyScope::All) => true,
        Some(existing) => existing == needed,
        None => false,
    }
}

#[allow(clippy::too_many_arguments)]
async fn submit_ready_or_action(
    control: &mut Control,
    pending: &mut HashMap<String, PendingRequest>,
    ready_scope: Option<&CallReadyScope>,
    desired_ready: bool,
    scope: CallReadyScope,
    receive_codec: CallVideoCodec,
    action: StagedAction,
    event_seq_before: u64,
    reply: oneshot::Sender<Result<Value>>,
) -> Result<()> {
    if ready_scope_covers(ready_scope, &scope) {
        return submit_staged_action(control, pending, action, event_seq_before, Some(reply)).await;
    }
    let effective_scope = if desired_ready {
        CallReadyScope::All
    } else {
        scope
    };
    submit_ready(
        control,
        pending,
        true,
        effective_scope,
        receive_codec,
        false,
        false,
        Some(action),
        event_seq_before,
        Some(reply),
    )
    .await
}

async fn submit_staged_action(
    control: &mut Control,
    pending: &mut HashMap<String, PendingRequest>,
    action: StagedAction,
    event_seq_before: u64,
    reply: Option<oneshot::Sender<Result<Value>>>,
) -> Result<()> {
    let rid = request_id();
    let (cmd, kind) = match action {
        StagedAction::Dial {
            contact,
            call_type,
            muted,
            camera_enabled,
        } => (
            CallCommand::Dial {
                request_id: rid.clone(),
                target: CallTarget::Direct {
                    contact_id: contact,
                },
                call_type,
                camera_enabled: (call_type == CallType::Video).then_some(camera_enabled),
                muted: muted.then_some(true),
            },
            PendingKind::Dial {
                is_conference: false,
                video_allowed: call_type == CallType::Video && control.capabilities.direct_video,
                muted,
                camera_enabled,
            },
        ),
        StagedAction::ConferenceStart {
            group,
            invitees,
            call_type,
            muted,
            camera_enabled,
        } => (
            CallCommand::Dial {
                request_id: rid.clone(),
                target: CallTarget::Conference {
                    group_id: group,
                    invitees,
                },
                call_type,
                camera_enabled: (call_type == CallType::Video).then_some(camera_enabled),
                muted: muted.then_some(true),
            },
            PendingKind::Dial {
                is_conference: true,
                video_allowed: call_type == CallType::Video
                    && control.capabilities.conference_video,
                muted,
                camera_enabled,
            },
        ),
        StagedAction::ConferenceJoin {
            invitation,
            muted,
            camera_enabled,
        } => (
            CallCommand::Join {
                request_id: rid.clone(),
                invitation_id: invitation.invitation_id,
                invitation_revision: invitation.revision,
                camera_enabled: camera_enabled.then_some(true),
                muted: muted.then_some(true),
            },
            PendingKind::Dial {
                is_conference: true,
                video_allowed: control.capabilities.conference_video,
                muted,
                camera_enabled,
            },
        ),
        StagedAction::Answer {
            call_id,
            muted,
            camera_off,
        } => {
            let Some(offer) = control
                .offer
                .as_ref()
                .filter(|o| call_id.as_deref().is_none_or(|id| id == o.call_id))
                .cloned()
            else {
                let err = anyhow!("offer_expired: no matching current incoming call offer");
                if let Some(r) = reply {
                    let _ = r.send(Err(anyhow!("{err:#}")));
                }
                return Err(err);
            };
            let is_video = offer.call_type == CallType::Video && control.capabilities.direct_video;
            let camera_enabled = is_video && !camera_off;
            (
                CallCommand::Answer {
                    request_id: rid.clone(),
                    call_id: offer.call_id,
                    expected_revision: offer.revision,
                    camera_enabled: (offer.call_type == CallType::Video).then_some(camera_enabled),
                    muted: muted.then_some(true),
                },
                PendingKind::Answer {
                    video_allowed: is_video,
                    muted,
                    camera_enabled,
                },
            )
        }
    };
    match send_json(&mut control.socket, &cmd).await {
        Ok(()) => {
            pending.insert(
                rid,
                PendingRequest {
                    kind,
                    event_seq_before,
                    reply,
                    sent_at: Instant::now(),
                },
            );
            Ok(())
        }
        Err(err) => {
            if let Some(r) = reply {
                let _ = r.send(Err(anyhow!("{err:#}")));
            }
            Err(err)
        }
    }
}

async fn rollback_failed_hangup(
    call: &mut ActiveSessionCall,
    current_video_source: &CameraSource,
    control: &mut Control,
    bus: &SharedEventBus,
) {
    call.stopping = false;
    call.pending_hangup = false;
    call.hangup_started_at = None;
    if call.camera_enabled && call.video_allowed {
        let _ = start_session_video_capture(call, current_video_source, control, bus).await;
    }
}

fn finalize_active_call(
    active_call: &mut Option<ActiveSessionCall>,
    bus: &Arc<SharedEventBus>,
    last_media_report: &mut Option<MediaInspectionReport>,
    rec_jobs: &mut RecordingJobs,
    ended: bool,
) {
    let Some(mut call) = active_call.take() else {
        return;
    };
    call.video_capture.take();
    drop(call.media);
    let final_media = call.inspector.report(Instant::now());
    *last_media_report = Some(final_media);
    bus.publish_media(None);

    let end_waiters: Vec<(bool, oneshot::Sender<Result<Value>>)> =
        call.end_waiters.drain(..).map(|w| (ended, w)).collect();
    if let Some(rec) = call.inspector.take_recorder() {
        rec_jobs.spawn(call.call_id.clone(), rec, Vec::new(), end_waiters);
    } else if let Some(job) = rec_jobs.latest_for_call_mut(&call.call_id) {
        job.end_waiters.extend(end_waiters);
    } else {
        let seq = bus.current_seq();
        for (ended, waiter) in end_waiters {
            let _ = waiter.send(Ok(json!({
                "callId": call.call_id,
                "hadCall": true,
                "ended": ended,
                "eventSeq": seq,
                "recording": Value::Null,
            })));
        }
    }
}

// ---------------------------------------------------------------------------
// IPC server connection handler & concurrent `wait` / `events.follow`
// ---------------------------------------------------------------------------

async fn handle_ipc_stream<R, W>(
    reader: R,
    mut writer: W,
    bus: Arc<SharedEventBus>,
    cmd_tx: mpsc::Sender<EngineCommand>,
    expected_secret: Option<String>,
) where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let bounded_reader = reader.take((MAX_IPC_LINE_BYTES + 1) as u64);
    let mut lines = BufReader::new(bounded_reader).lines();
    let line = match timeout(Duration::from_secs(5), lines.next_line()).await {
        Ok(Ok(Some(line))) => line,
        _ => return,
    };
    let Some(req) = ipc_server::admit_request(&line, expected_secret.as_deref(), &mut writer).await
    else {
        return;
    };
    bus.touch_activity();
    let req_id = req.get("id").cloned();
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    let mut peer_reader = lines.into_inner().into_inner().into_inner();
    if op == "events.follow" {
        ipc_server::follow_events(&bus, &req, &mut writer, &mut peer_reader).await;
        return;
    }

    let mut stop_flushed_tx: Option<oneshot::Sender<()>> = None;
    let Some(result) =
        ipc_server::run_request(req, &bus, &cmd_tx, &mut peer_reader, &mut stop_flushed_tx).await
    else {
        return;
    };

    let envelope = match result {
        Ok(val) => ipc_ok(req_id.as_ref(), val),
        Err(err) => {
            let (_, code) = crate::outcome::classify(&err);
            ipc_err(req_id.as_ref(), &code, err.to_string())
        }
    };
    let _ = writer
        .write_all(format!("{}\n", serde_json::to_string(&envelope).unwrap_or_default()).as_bytes())
        .await;
    let _ = writer.flush().await;
    if let Some(ftx) = stop_flushed_tx {
        let _ = ftx.send(());
    }
}

fn matches_media_entry(args: &SessionWaitArgs, entry: &(String, MediaInspectionReport)) -> bool {
    args.call_id.as_deref().is_none_or(|id| id == entry.0) && args.matches_media(&entry.1)
}

async fn run_wait_request(bus: &Arc<SharedEventBus>, request: &Value) -> Result<Value> {
    let _waiter = bus.enter_waiter();
    let args: SessionWaitArgs =
        serde_json::from_value(request.clone()).context("invalid wait filter arguments")?;
    let max_wait = Duration::from_secs(args.timeout.clamp(1, 3600));
    let mut rx = bus.subscribe();
    let mut media_rx = bus.subscribe_media();

    let mut wait = ipc_server::WaitMatch {
        args: &args,
        wait_media_only: args.has_media_predicate() && !args.has_event_predicate(),
        matched_event: None,
        last_seen: args.after,
    };
    if let Some(done) = wait.scan_buffered(bus, &media_rx) {
        return done;
    }

    let deadline = tokio::time::Instant::now() + max_wait;

    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(wait.timeout_error(bus));
        }
        let remaining = deadline - now;
        tokio::select! {
            _ = tokio::time::sleep(remaining) => {
                return Err(wait.timeout_error(bus));
            }
            ev = rx.recv() => {
                if let Some(done) = wait.on_broadcast(ev, bus, &media_rx) {
                    return done;
                }
            }
            changed = media_rx.changed(), if args.has_media_predicate() => {
                if changed.is_err() {
                    return Err(failure(3, "session_stopped", "call session closed"));
                }
                if let Some(entry) = media_rx.borrow().clone() {
                    if matches_media_entry(&args, &entry)
                        && (wait.wait_media_only || wait.matched_event.is_some())
                    {
                        return Ok(json!({
                            "matched": true,
                            "eventSeq": bus.current_seq(),
                            "event": wait.matched_event,
                            "media": entry.1,
                        }));
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Unit & mock-server integration tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::{
            ws::{Message as AxumMsg, WebSocket},
            State, WebSocketUpgrade,
        },
        response::IntoResponse,
        routing::get,
        Router,
    };
    use wechat_core::{
        call_types::{
            CallCapabilities, CallControl, CallKind, CallMembership, CallParticipant,
            CallParticipantStatus, CallVideoFormat, CallVideoMode, CallView, CallsAvailability,
            CALL_PROTOCOL_VERSION,
        },
        calls::pcm_envelope::{encode_pcm_chunk, encode_video, MediaHeader, FLAG_KEYFRAME},
    };

    #[test]
    fn wait_matcher_filters_events_and_media_predicates() {
        let peer_ev = json!({
            "seq": 5,
            "type": "call.peer_status",
            "callId": "call-1",
            "participantId": "wxid_bob",
            "status": { "code": 3, "kind": "acknowledged" }
        });
        let args = SessionWaitArgs {
            peer_statuses: vec!["acknowledged".into()],
            participant: Some("wxid_bob".into()),
            ..Default::default()
        };
        assert!(args.matches_event(&peer_ev));
        let wrong = SessionWaitArgs {
            peer_statuses: vec!["joined".into()],
            ..Default::default()
        };
        assert!(!wrong.matches_event(&peer_ev));

        let ctrl_ev = json!({
            "seq": 6,
            "type": "call.control",
            "callId": "call-1",
            "participantId": "wxid_bob",
            "control": { "kind": "microphone", "muted": true }
        });
        let mic_wait = SessionWaitArgs {
            control_kind: Some("microphone".into()),
            control_value: Some(true),
            ..Default::default()
        };
        assert!(mic_wait.matches_event(&ctrl_ev));
        let unmute_wait = SessionWaitArgs {
            control_kind: Some("microphone".into()),
            control_value: Some(false),
            ..Default::default()
        };
        assert!(!unmute_wait.matches_event(&ctrl_ev));

        let part_ev = json!({
            "seq": 7,
            "type": "participant.updated",
            "callId": "conf-1",
            "revision": 2,
            "participant": {
                "participantId": "p-bob",
                "contactId": "wxid_bob",
                "membership": "joined",
                "microphoneEnabled": false,
                "cameraEnabled": true,
                "status": { "code": 1, "kind": "joined" }
            }
        });
        let part_wait = SessionWaitArgs {
            participant: Some("wxid_bob".into()),
            membership: Some("joined".into()),
            mic: Some(false),
            camera: Some(true),
            ..Default::default()
        };
        assert!(part_wait.matches_event(&part_ev));
    }

    #[derive(Clone, Default)]
    struct MockDaemonState {
        commands: Arc<Mutex<Vec<Value>>>,
        reject_next_hangups: Arc<AtomicUsize>,
    }

    fn test_jpeg(r: u8, g: u8, b: u8) -> Vec<u8> {
        let img = image::RgbImage::from_fn(32, 24, |_, _| image::Rgb([r, g, b]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, image::ImageFormat::Jpeg)
            .unwrap();
        out.into_inner()
    }

    async fn mock_control_ws(
        ws: WebSocketUpgrade,
        State(state): State<MockDaemonState>,
    ) -> impl IntoResponse {
        ws.on_upgrade(move |socket| handle_mock_control(socket, state))
    }

    #[expect(clippy::too_many_lines)]
    async fn handle_mock_control(mut socket: WebSocket, state: MockDaemonState) {
        let _ = socket.recv().await; // call.hello
        let hello = CallEvent::Hello {
            protocol_version: CALL_PROTOCOL_VERSION,
            client_id: "mock-client-1".into(),
            capabilities: CallCapabilities {
                direct_audio: true,
                direct_video: true,
                conference_audio: true,
                conference_video: true,
                conference_create: true,
                conference_join: true,
                conference_invite: true,
            },
            availability: CallsAvailability {
                busy: false,
                owned_by_this_client: false,
            },
            current_offer: None,
            current_pending_offer: None,
            current_call: None,
            audio_format: CallAudioFormat::default(),
            video_capabilities: Some(wechat_core::call_types::CallVideoCapabilities {
                send_codecs: vec![CallVideoCodec::Jpeg],
                receive_codecs: vec![CallVideoCodec::Jpeg],
                max_width: Some(320),
                max_height: Some(240),
                max_fps: Some(10),
            }),
            conference_invitations: vec![],
        };
        let _ = socket
            .send(AxumMsg::Text(serde_json::to_string(&hello).unwrap().into()))
            .await;

        let mut revision = 1u32;
        while let Some(Ok(AxumMsg::Text(text))) = socket.recv().await {
            let cmd: Value = serde_json::from_str(&text).unwrap();
            state.commands.lock().unwrap().push(cmd.clone());
            let rid = cmd["requestId"].as_str().unwrap_or("").to_owned();
            match cmd["type"].as_str().unwrap_or("") {
                "call.ready" => {
                    let res = CallEvent::CommandResult {
                        request_id: rid,
                        status: CallCommandStatus::Accepted,
                        call_id: None,
                        owner_token: None,
                        code: None,
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&res).unwrap().into()))
                        .await;
                    let avail = CallEvent::Availability {
                        availability: CallsAvailability {
                            busy: false,
                            owned_by_this_client: false,
                        },
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&avail).unwrap().into()))
                        .await;
                }
                "call.dial" => {
                    let call_type = if cmd["callType"] == "video" {
                        CallType::Video
                    } else {
                        CallType::Voice
                    };
                    let res = CallEvent::CommandResult {
                        request_id: rid,
                        status: CallCommandStatus::Accepted,
                        call_id: Some("call-mock-1".into()),
                        owner_token: Some("secret-owner-tok".into()),
                        code: None,
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&res).unwrap().into()))
                        .await;
                    let ack = CallEvent::PeerStatus {
                        call_id: "call-mock-1".into(),
                        participant_id: "wxid_bob".into(),
                        status: CallParticipantStatus::from_code(3),
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&ack).unwrap().into()))
                        .await;
                    revision += 1;
                    let connected = CallEvent::State {
                        call: CallView {
                            call_id: "call-mock-1".into(),
                            revision,
                            kind: CallKind::Direct,
                            call_type,
                            direction: CallDirection::Outgoing,
                            state: CallState::Connected,
                            group_id: None,
                            participants: vec![CallParticipant {
                                participant_id: "wxid_bob".into(),
                                contact_id: "wxid_bob".into(),
                                membership: CallMembership::Joined,
                                microphone_enabled: Some(true),
                                camera_enabled: Some(call_type == CallType::Video),
                                status: Some(CallParticipantStatus::from_code(1)),
                            }],
                            owned_by_this_client: true,
                            controls: vec![],
                        },
                    };
                    let _ = socket
                        .send(AxumMsg::Text(
                            serde_json::to_string(&connected).unwrap().into(),
                        ))
                        .await;
                    let joined = CallEvent::PeerStatus {
                        call_id: "call-mock-1".into(),
                        participant_id: "wxid_bob".into(),
                        status: CallParticipantStatus::from_code(1),
                    };
                    let _ = socket
                        .send(AxumMsg::Text(
                            serde_json::to_string(&joined).unwrap().into(),
                        ))
                        .await;
                }
                "call.mute" => {
                    let muted = cmd["muted"].as_bool().unwrap_or(false);
                    let res = CallEvent::CommandResult {
                        request_id: rid,
                        status: CallCommandStatus::Accepted,
                        call_id: Some("call-mock-1".into()),
                        owner_token: None,
                        code: None,
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&res).unwrap().into()))
                        .await;
                    // Simulate peer also toggling microphone back so we test call.control delivery.
                    let ctrl = CallEvent::Control {
                        call_id: "call-mock-1".into(),
                        participant_id: "wxid_bob".into(),
                        control: CallControl::Microphone { muted },
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&ctrl).unwrap().into()))
                        .await;
                }
                "call.hangup" | "call.cancel" => {
                    if state
                        .reject_next_hangups
                        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
                        .is_ok()
                    {
                        let res = CallEvent::CommandResult {
                            request_id: rid,
                            status: CallCommandStatus::Error,
                            call_id: Some("call-mock-1".into()),
                            owner_token: None,
                            code: Some(wechat_core::call_types::CallErrorCode::Stale),
                        };
                        let _ = socket
                            .send(AxumMsg::Text(serde_json::to_string(&res).unwrap().into()))
                            .await;
                        continue;
                    }
                    let res = CallEvent::CommandResult {
                        request_id: rid,
                        status: CallCommandStatus::Accepted,
                        call_id: Some("call-mock-1".into()),
                        owner_token: None,
                        code: None,
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&res).unwrap().into()))
                        .await;
                    revision += 1;
                    let ended = CallEvent::State {
                        call: CallView {
                            call_id: "call-mock-1".into(),
                            revision,
                            kind: CallKind::Direct,
                            call_type: CallType::Video,
                            direction: CallDirection::Outgoing,
                            state: CallState::Ended,
                            group_id: None,
                            participants: vec![],
                            owned_by_this_client: false,
                            controls: vec![],
                        },
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&ended).unwrap().into()))
                        .await;
                    let avail = CallEvent::Availability {
                        availability: CallsAvailability {
                            busy: false,
                            owned_by_this_client: false,
                        },
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&avail).unwrap().into()))
                        .await;
                }
                _ => {
                    let res = CallEvent::CommandResult {
                        request_id: rid,
                        status: CallCommandStatus::Accepted,
                        call_id: None,
                        owner_token: None,
                        code: None,
                    };
                    let _ = socket
                        .send(AxumMsg::Text(serde_json::to_string(&res).unwrap().into()))
                        .await;
                }
            }
        }
    }

    async fn mock_media_ws(ws: WebSocketUpgrade) -> impl IntoResponse {
        ws.on_upgrade(handle_mock_media)
    }

    async fn handle_mock_media(mut socket: WebSocket) {
        let _ = socket.recv().await; // media.attach
        let ready = CallEvent::MediaReady {
            protocol_version: CALL_PROTOCOL_VERSION,
            send_tracks: vec![
                CallTrack::Audio {
                    id: 1,
                    generation: 1,
                    direction: CallTrackDirection::Send,
                    format: CallAudioFormat::default(),
                    participant_id: None,
                },
                CallTrack::Video {
                    id: 65_537,
                    generation: 1,
                    direction: CallTrackDirection::Send,
                    format: CallVideoFormat {
                        codec: CallVideoCodec::Jpeg,
                        mode: CallVideoMode::Transcoded,
                        max_width: 320,
                        max_height: 240,
                        max_fps: 10,
                        bitrate_kbps: None,
                    },
                    participant_id: None,
                    active: true,
                },
            ],
            receive_tracks: vec![
                CallTrack::Audio {
                    id: 2,
                    generation: 1,
                    direction: CallTrackDirection::Receive,
                    format: CallAudioFormat::default(),
                    participant_id: Some("wxid_bob".into()),
                },
                CallTrack::Video {
                    id: 65_538,
                    generation: 1,
                    direction: CallTrackDirection::Receive,
                    format: CallVideoFormat {
                        codec: CallVideoCodec::Jpeg,
                        mode: CallVideoMode::Transcoded,
                        max_width: 320,
                        max_height: 240,
                        max_fps: 10,
                        bitrate_kbps: None,
                    },
                    participant_id: Some("wxid_bob".into()),
                    active: true,
                },
            ],
        };
        let _ = socket
            .send(AxumMsg::Text(serde_json::to_string(&ready).unwrap().into()))
            .await;

        // Echo incoming TX PCM back on RX audio track 2, and inject a green JPEG on RX video track 65538.
        let green = test_jpeg(20, 210, 30);
        let mut video_seq = 0u64;
        let mut rx_audio_seq = 0u64;
        while let Some(Ok(msg)) = socket.recv().await {
            if let AxumMsg::Binary(bytes) = msg {
                if let Ok(wire) = WireMediaFrame::decode(&bytes) {
                    if wire.kind == MediaPayloadKind::PcmS16le {
                        let echoed = encode_pcm_chunk(
                            MediaHeader {
                                track_id: 2,
                                generation: 1,
                                sequence: rx_audio_seq,
                                timestamp_micros: rx_audio_seq * 20_000,
                            },
                            wire.payload(),
                        )
                        .unwrap();
                        rx_audio_seq += 1;
                        let _ = socket.send(AxumMsg::Binary(echoed.into())).await;
                        if rx_audio_seq % 3 == 1 {
                            let vframe = encode_video(
                                MediaPayloadKind::Jpeg,
                                FLAG_KEYFRAME,
                                MediaHeader {
                                    track_id: 65_538,
                                    generation: 1,
                                    sequence: video_seq,
                                    timestamp_micros: video_seq * 100_000,
                                },
                                &green,
                            )
                            .unwrap();
                            video_seq += 1;
                            let _ = socket.send(AxumMsg::Binary(vframe.into())).await;
                        }
                    }
                }
            }
        }
    }

    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn session_end_to_end_ipc_dial_tone_fft_video_snapshot_record_and_hangup() {
        let state = MockDaemonState::default();
        let router = Router::new()
            .route(
                "/v1/accounts/test-account/calls/socket",
                get(mock_control_ws),
            )
            .route(
                "/v1/accounts/test-account/calls/{call_id}/media",
                get(mock_media_ws),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let temp = tempfile::tempdir().unwrap();
        let session_dir = temp.path().join("sess");
        let rec_dir = temp.path().join("rec");
        let snap_path = temp.path().join("frame.jpg");

        let remote = super::super::tests::remote(addr);
        let opts = SessionRunOptions {
            name: "agent-a".into(),
            dir: Some(session_dir.clone()),
            ready: true,
            audio: "tone:440:0.3".into(),
            output: "null".into(),
            video: "off".into(),
            receive_video_codec: "jpeg".into(),
            record_dir: Some(rec_dir.clone()),
            snapshot_interval: 0,
            stats_interval: 150,
            idle_timeout: 60,
        };

        let runner = tokio::spawn(async move {
            run_foreground(&remote, opts, false, false, None)
                .await
                .unwrap();
        });

        // Wait until session IPC accepts `status`.
        let mut ready_status = None;
        for _ in 0..40 {
            if let Ok(st) = ipc_call_dir(
                &session_dir,
                json!({ "op": "status" }),
                Duration::from_millis(400),
            )
            .await
            {
                if st["session"]["ready"] == true {
                    ready_status = Some(st);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let st = ready_status.expect("session should become ready");
        assert_eq!(st["session"]["name"], "agent-a");
        assert_eq!(st["session"]["audioSource"], "tone:440:0.3");

        // Dial a video call (camera off because video source is off, still receives video).
        let dial_res = ipc_call_dir(
            &session_dir,
            json!({
                "op": "dial",
                "contact": "wxid_bob",
                "video": true,
                "cameraOff": true
            }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(dial_res["callId"], "call-mock-1");
        let after = dial_res["eventSeq"].as_u64().unwrap();

        // Wait for peer_status: acknowledged, then state: connected, then FFT ~440 Hz + video frames.
        let ack_wait = ipc_call_dir(
            &session_dir,
            json!({
                "op": "wait",
                "after": after,
                "timeout": 5,
                "peerStatuses": ["acknowledged"]
            }),
            Duration::from_secs(6),
        )
        .await
        .unwrap();
        assert_eq!(ack_wait["event"]["type"], "call.peer_status");
        assert_eq!(ack_wait["event"]["status"]["kind"], "acknowledged");

        let media_wait = ipc_call_dir(
            &session_dir,
            json!({
                "op": "wait",
                "after": after,
                "timeout": 5,
                "audioFrames": 10,
                "dominantHz": 440.0,
                "hzTolerance": 25.0,
                "videoFrames": 2
            }),
            Duration::from_secs(6),
        )
        .await
        .unwrap();
        assert_eq!(media_wait["matched"], true);

        // Save snapshot and verify green pixels & file created.
        let snap_res = ipc_call_dir(
            &session_dir,
            json!({ "op": "snapshot", "out": snap_path.display().to_string() }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(snap_path.is_file());
        let mean_rgb = snap_res["snapshots"][0]["meanRgb"].as_array().unwrap();
        assert!(mean_rgb[1].as_f64().unwrap() > 180.0);
        assert!(mean_rgb[0].as_f64().unwrap() < 60.0);

        // Mute and wait for peer call.control echo.
        let mute_res = ipc_call_dir(
            &session_dir,
            json!({ "op": "mute", "muted": true }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(mute_res["muted"], true);
        let ctrl_wait = ipc_call_dir(
            &session_dir,
            json!({
                "op": "wait",
                "after": mute_res["eventSeq"],
                "timeout": 5,
                "controlKind": "microphone",
                "controlValue": true
            }),
            Duration::from_secs(6),
        )
        .await
        .unwrap();
        assert_eq!(ctrl_wait["event"]["control"]["muted"], true);

        // Hangup cleanly and confirm recording manifest & WAVs were written.
        let hangup_res = ipc_call_dir(
            &session_dir,
            json!({ "op": "hangup" }),
            Duration::from_secs(8),
        )
        .await
        .unwrap();
        assert_eq!(hangup_res["ended"], true);
        let manifest_path = hangup_res["recording"]["manifest"].as_str().unwrap();
        assert!(Path::new(manifest_path).is_file());
        let rx_wav = hangup_res["recording"]["audioRxMixed"].as_str().unwrap();
        assert!(fs::metadata(rx_wav).unwrap().len() > 44);

        // Verify no secret ownerToken ever leaked into events.jsonl.
        let events_log = fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
        assert!(!events_log.contains("secret-owner-tok"));
        assert!(!events_log.contains("ownerToken"));

        // Stop session cleanly.
        let stop_res = ipc_call_dir(
            &session_dir,
            json!({ "op": "stop", "hangup": false }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(stop_res["state"], "stopped");

        runner.await.unwrap();
        let ready_count = state
            .commands
            .lock()
            .unwrap()
            .iter()
            .filter(|cmd| cmd["type"] == "call.ready")
            .count();
        assert_eq!(
            ready_count, 1,
            "calls.availability must not trigger repeated call.ready commands"
        );
        server.abort();
    }

    #[test]
    fn cli_parses_negative_rms_protocol_enums_and_run_only_exit_with_parent() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(subcommand)]
            cmd: SessionCommand,
        }

        let parsed = Wrapper::try_parse_from([
            "session",
            "wait",
            "--min-rms-db",
            "-35.5",
            "--state",
            "offered",
            "--peer-status",
            "invited",
            "--peer-status",
            "cancelled",
            "--participant-status",
            "undefined",
            "--membership",
            "unknown",
        ])
        .expect("valid wait args should parse");
        match parsed.cmd {
            SessionCommand::Wait(args) => {
                assert_eq!(args.min_rms_db, Some(-35.5));
                assert_eq!(args.states, vec!["offered"]);
                assert_eq!(args.peer_statuses, vec!["invited", "cancelled"]);
                assert_eq!(args.participant_status.as_deref(), Some("undefined"));
                assert_eq!(args.membership.as_deref(), Some("unknown"));
            }
            _ => panic!("expected wait command"),
        }

        // `--exit-with-parent` is accepted on foreground `run` and rejected on detached `start`.
        assert!(Wrapper::try_parse_from(["session", "run", "--exit-with-parent"]).is_ok());
        assert!(Wrapper::try_parse_from(["session", "start", "--exit-with-parent"]).is_err());
    }

    #[tokio::test]
    async fn wait_preserves_buffered_event_for_later_media_and_enforces_call_id() {
        let bus = SharedEventBus::new(None, None).unwrap();
        let ev_seq = bus.emit(json!({
            "type": "call.state",
            "call": { "callId": "call-2", "state": "connected" }
        }));
        assert_eq!(ev_seq, 1);

        // Publish stale/other-call media first; a combined wait for call-2 must not match it,
        // and must preserve the already-buffered `call.state` until call-2's media arrives.
        let mut wrong_inspector = CallMediaInspector::new(16_000);
        let now = Instant::now();
        let tone: Vec<i16> = (0..320)
            .map(|i| ((std::f64::consts::TAU * 440.0 * i as f64 / 16_000.0).sin() * 10000.0) as i16)
            .collect();
        for _ in 0..12 {
            wrong_inspector.observe_receive_audio(2, None, &tone, now);
        }
        let report = wrong_inspector.report(now);
        bus.publish_media(Some(("call-1".into(), report.clone())));

        let bus_c = bus.clone();
        let wait_task = tokio::spawn(async move {
            run_wait_request(
                &bus_c,
                &json!({
                    "after": 0,
                    "timeout": 3,
                    "callId": "call-2",
                    "states": ["connected"],
                    "audioFrames": 10
                }),
            )
            .await
        });

        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(!wait_task.is_finished(), "must not match call-1 media");
        bus.publish_media(Some(("call-2".into(), report)));

        let matched = wait_task.await.unwrap().unwrap();
        assert_eq!(matched["matched"], true);
        assert_eq!(matched["event"]["call"]["callId"], "call-2");
        assert!(matched.get("media").is_some());
    }

    #[tokio::test]
    async fn ipc_stream_rejects_oversized_line_without_unbounded_buffering() {
        let bus = SharedEventBus::new(None, None).unwrap();
        let (cmd_tx, _cmd_rx) = mpsc::channel(4);
        let oversized = format!("{}\n", "x".repeat(MAX_IPC_LINE_BYTES + 256));
        let (mut client_sock, server_sock) = tokio::io::duplex(4096);
        let handler = tokio::spawn(async move {
            let (r, w) = tokio::io::split(server_sock);
            handle_ipc_stream(r, w, bus, cmd_tx, None).await;
        });
        let write_task = tokio::spawn(async move {
            let _ = client_sock.write_all(oversized.as_bytes()).await;
            let mut reply = String::new();
            let _ = client_sock.read_to_string(&mut reply).await;
            reply
        });
        handler.await.unwrap();
        let reply = write_task.await.unwrap();
        assert!(reply.contains("exceeds size limit"), "got reply: {reply}");
    }

    #[tokio::test]
    async fn record_start_during_active_recording_finishes_first_asynchronously_without_stalling() {
        let state = MockDaemonState::default();
        let router = Router::new()
            .route(
                "/v1/accounts/test-account/calls/socket",
                get(mock_control_ws),
            )
            .route(
                "/v1/accounts/test-account/calls/{call_id}/media",
                get(mock_media_ws),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let temp = tempfile::tempdir().unwrap();
        let session_dir = temp.path().join("sess");
        let rec_root = temp.path().join("auto-rec");
        let rec_second = temp.path().join("manual-rec");

        let remote = super::super::tests::remote(addr);
        let opts = SessionRunOptions {
            name: "rec-test".into(),
            dir: Some(session_dir.clone()),
            ready: true,
            audio: "tone:440:0.3".into(),
            output: "null".into(),
            video: "off".into(),
            receive_video_codec: "jpeg".into(),
            record_dir: Some(rec_root.clone()),
            snapshot_interval: 0,
            stats_interval: 200,
            idle_timeout: 60,
        };
        let runner = tokio::spawn(async move {
            run_foreground(&remote, opts, false, false, None)
                .await
                .unwrap();
        });

        for _ in 0..40 {
            if let Ok(st) = ipc_call_dir(
                &session_dir,
                json!({ "op": "status" }),
                Duration::from_millis(400),
            )
            .await
            {
                if st["session"]["ready"] == true {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let dial_res = ipc_call_dir(
            &session_dir,
            json!({ "op": "dial", "contact": "wxid_bob", "video": true, "cameraOff": true }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let after_dial = dial_res["eventSeq"].as_u64().unwrap();

        // Wait for a few audio/video frames so the auto-recording captures real media.
        ipc_call_dir(
            &session_dir,
            json!({
                "op": "wait",
                "after": after_dial,
                "timeout": 5,
                "audioFrames": 5,
                "videoFrames": 2
            }),
            Duration::from_secs(6),
        )
        .await
        .unwrap();

        // Starting a new recording while auto-recording is active must return promptly,
        // detach the first recording asynchronously, and emit `recording.stopped` for it.
        let rec2_start = ipc_call_dir(
            &session_dir,
            json!({ "op": "record.start", "dir": rec_second.display().to_string() }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(rec2_start["recording"]["active"], true);
        let after_rec2_start = rec2_start["eventSeq"].as_u64().unwrap();

        // First recording completes asynchronously and emits `recording.stopped`.
        let first_stopped = ipc_call_dir(
            &session_dir,
            json!({
                "op": "wait",
                "after": after_rec2_start,
                "timeout": 15,
                "events": ["recording.stopped"]
            }),
            Duration::from_secs(16),
        )
        .await
        .unwrap();
        let first_manifest = first_stopped["event"]["recording"]["manifest"]
            .as_str()
            .expect("first recording manifest");
        assert!(Path::new(first_manifest).is_file());
        assert!(
            Path::new(first_manifest).starts_with(&rec_root),
            "first recording should live under auto-rec: {first_manifest}"
        );

        // Stop the second recording and verify its manifest is also written.
        let rec2_stop = ipc_call_dir(
            &session_dir,
            json!({ "op": "record.stop" }),
            Duration::from_secs(15),
        )
        .await
        .unwrap();
        let second_manifest = rec2_stop["recording"]["manifest"]
            .as_str()
            .expect("second recording manifest");
        assert!(Path::new(second_manifest).is_file());
        assert!(Path::new(second_manifest).starts_with(&rec_second));

        ipc_call_dir(
            &session_dir,
            json!({ "op": "hangup" }),
            Duration::from_secs(8),
        )
        .await
        .unwrap();
        ipc_call_dir(
            &session_dir,
            json!({ "op": "stop", "hangup": false }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        runner.await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn idle_timeout_waits_for_active_wait_then_stops_when_idle() {
        let state = MockDaemonState::default();
        let router = Router::new()
            .route(
                "/v1/accounts/test-account/calls/socket",
                get(mock_control_ws),
            )
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let temp = tempfile::tempdir().unwrap();
        let session_dir = temp.path().join("sess-idle");
        let remote = super::super::tests::remote(addr);
        let opts = SessionRunOptions {
            name: "idle-test".into(),
            dir: Some(session_dir.clone()),
            ready: true,
            audio: "silence".into(),
            output: "null".into(),
            video: "off".into(),
            receive_video_codec: "jpeg".into(),
            record_dir: None,
            snapshot_interval: 0,
            stats_interval: 0,
            idle_timeout: 1,
        };
        let runner = tokio::spawn(async move {
            run_foreground(&remote, opts, false, false, None)
                .await
                .unwrap();
        });

        for _ in 0..40 {
            if let Ok(st) = ipc_call_dir(
                &session_dir,
                json!({ "op": "status" }),
                Duration::from_millis(300),
            )
            .await
            {
                if st["session"]["ready"] == true {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }

        // A 2-second wait exceeds the 1-second idle timeout; the session must stay alive
        // throughout the wait (returning wait_timeout, NOT session_stopped).
        let wait_err = ipc_call_dir(
            &session_dir,
            json!({
                "op": "wait",
                "after": 0,
                "timeout": 2,
                "events": ["call.offered"]
            }),
            Duration::from_secs(5),
        )
        .await
        .expect_err("wait should time out without session stopping");
        let err_msg = wait_err.to_string();
        assert!(
            err_msg.contains("timed out"),
            "expected wait_timeout, got: {err_msg}"
        );

        // Session is still alive right after wait returns; once left idle >1s it exits cleanly.
        tokio::time::timeout(Duration::from_secs(4), runner)
            .await
            .expect("session should stop after becoming idle")
            .unwrap();
        let events_log = fs::read_to_string(session_dir.join("events.jsonl")).unwrap();
        assert!(
            events_log.contains("\"reason\":\"idle_timeout\""),
            "expected idle_timeout stop event, got: {events_log}"
        );
        server.abort();
    }

    #[tokio::test]
    async fn rejected_hangup_rolls_back_stopping_and_keeps_call_active() {
        let state = MockDaemonState::default();
        state.reject_next_hangups.store(1, Ordering::Release);
        let router = Router::new()
            .route(
                "/v1/accounts/test-account/calls/socket",
                get(mock_control_ws),
            )
            .route(
                "/v1/accounts/test-account/calls/{call_id}/media",
                get(mock_media_ws),
            )
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let temp = tempfile::tempdir().unwrap();
        let session_dir = temp.path().join("sess-hangup-reject");
        let remote = super::super::tests::remote(addr);
        let opts = SessionRunOptions {
            name: "hangup-rollback".into(),
            dir: Some(session_dir.clone()),
            ready: true,
            audio: "tone:440:0.25".into(),
            output: "null".into(),
            video: "off".into(),
            receive_video_codec: "jpeg".into(),
            record_dir: None,
            snapshot_interval: 0,
            stats_interval: 0,
            idle_timeout: 60,
        };
        let runner = tokio::spawn(async move {
            run_foreground(&remote, opts, false, false, None)
                .await
                .unwrap();
        });

        for _ in 0..40 {
            if let Ok(st) = ipc_call_dir(
                &session_dir,
                json!({ "op": "status" }),
                Duration::from_millis(300),
            )
            .await
            {
                if st["session"]["ready"] == true {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }

        ipc_call_dir(
            &session_dir,
            json!({ "op": "dial", "contact": "wxid_bob" }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        ipc_call_dir(
            &session_dir,
            json!({ "op": "wait", "after": 0, "timeout": 5, "audioFrames": 3 }),
            Duration::from_secs(6),
        )
        .await
        .unwrap();

        // First hangup is rejected with stale_revision; session must roll back `stopping`
        // and allow a subsequent hangup to succeed.
        let err = ipc_call_dir(
            &session_dir,
            json!({ "op": "hangup" }),
            Duration::from_secs(5),
        )
        .await
        .expect_err("first hangup should be rejected");
        assert!(err.to_string().contains("hangup rejected"), "err: {err}");

        let st = ipc_call_dir(
            &session_dir,
            json!({ "op": "status" }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(st["local"]["owned"], true);
        assert_eq!(st["local"]["mediaAttached"], true);

        let ok = ipc_call_dir(
            &session_dir,
            json!({ "op": "hangup" }),
            Duration::from_secs(8),
        )
        .await
        .unwrap();
        assert_eq!(ok["ended"], true);

        ipc_call_dir(
            &session_dir,
            json!({ "op": "stop", "hangup": false }),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        runner.await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn stdio_queue_bounds_size_and_drops_media_stats_first() {
        let queue = StdioQueue::new(3);
        queue.push("stats-1".into(), StdioPriority::Stats);
        queue.push("event-1".into(), StdioPriority::Event);
        queue.push("stats-2".into(), StdioPriority::Stats);
        // Queue is full (3). Pushing a reply must evict stats-1 first, keeping event-1 & stats-2.
        queue.push("reply-1".into(), StdioPriority::Reply);
        // Pushing another event must evict stats-2, keeping event-1 & reply-1.
        queue.push("event-2".into(), StdioPriority::Event);
        // Queue now has [event-1, reply-1, event-2]; a new stats entry is dropped without evicting them.
        queue.push("stats-3".into(), StdioPriority::Stats);
        queue.close();

        let mut drained = Vec::new();
        while let Some(line) = queue.pop_wait().await {
            drained.push(line);
        }
        assert_eq!(drained, vec!["event-1", "reply-1", "event-2"]);
    }

    #[test]
    fn event_log_truncates_on_restart_and_rotates_at_limit() {
        let temp = tempfile::tempdir().unwrap();
        let log_path = temp.path().join("events.jsonl");

        let bus1 = SharedEventBus::with_max_log_bytes(Some(&log_path), None, 256).unwrap();
        bus1.emit(json!({ "type": "old.event", "payload": "first-run" }));
        drop(bus1);

        // Starting a new bus on the same file truncates previous run's entries and starts seq at 1.
        let bus2 = SharedEventBus::with_max_log_bytes(Some(&log_path), None, 256).unwrap();
        for i in 0..8 {
            bus2.emit(json!({
                "type": "new.event",
                "idx": i,
                "pad": "aaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            }));
        }
        drop(bus2);

        let current = fs::read_to_string(&log_path).unwrap();
        assert!(
            !current.contains("first-run"),
            "restart must truncate old log"
        );
        let rotated = log_path.with_extension("jsonl.1");
        assert!(
            rotated.is_file(),
            "event log should rotate once size cap is exceeded"
        );
        let rotated_text = fs::read_to_string(&rotated).unwrap();
        assert!(!rotated_text.contains("first-run"));
    }

    #[tokio::test]
    async fn disconnected_follower_and_waiter_release_waiter_guard_immediately() {
        for req_line in [
            "{\"op\":\"events.follow\",\"after\":0}\n",
            "{\"op\":\"wait\",\"after\":0,\"timeout\":60,\"events\":[\"call.offered\"]}\n",
        ] {
            let bus = SharedEventBus::new(None, None).unwrap();
            let (cmd_tx, _cmd_rx) = mpsc::channel(4);
            let (mut client_sock, server_sock) = tokio::io::duplex(4096);
            let bus_h = bus.clone();
            let handler = tokio::spawn(async move {
                let (r, w) = tokio::io::split(server_sock);
                handle_ipc_stream(r, w, bus_h, cmd_tx, None).await;
            });

            client_sock.write_all(req_line.as_bytes()).await.unwrap();
            client_sock.flush().await.unwrap();
            for _ in 0..40 {
                if bus.has_active_waiters() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(
                bus.has_active_waiters(),
                "handler should hold active waiter for {req_line}"
            );

            // Simulate Ctrl-C / peer disconnect with no events flowing.
            drop(client_sock);
            tokio::time::timeout(Duration::from_secs(2), handler)
                .await
                .expect("handler must exit promptly on peer disconnect")
                .unwrap();
            assert!(
                !bus.has_active_waiters(),
                "WaiterGuard must be released on peer disconnect for {req_line}"
            );
        }
    }
}
