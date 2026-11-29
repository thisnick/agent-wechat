//! Native desktop voice and video calling bridge built on `wechat-call-client`
//! and `wechat-audio`.
//!
//! All bearer credentials, custom CA roots, and `ownerToken` values stay inside
//! Rust. The WebView receives sanitized Calls Protocol v3 events, track lists,
//! normalized audio levels, and raw JPEG video frames over Tauri IPC channels.

use crate::{hub, Desktop};
use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::{
    ipc::{Channel, InvokeResponseBody, JavaScriptChannelId},
    State, Webview,
};
use tokio::{
    sync::{mpsc, oneshot, watch, Mutex, Notify},
    time::{interval, timeout, MissedTickBehavior},
};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};
use wechat_call_client::{
    audio::{AudioDeviceOptions, LocalAudio, ReceiveAudio, SignalLevel},
    media::MediaClient,
    transport::{
        debug_call, event_json, send_json, CallClientError, CallEndpoint, ControlClient,
        OwnerResult,
    },
    video::{self, CameraSource, LocalCameraCapture, ReceiveVideo},
};
use wechat_call_contracts::{
    call_types::{
        CallCommand, CallCommandStatus, CallEvent, CallReadyScope, CallState, CallTarget,
        CallTrack, CallType, CallVideoFormat,
    },
    pcm_envelope::{MediaPayloadKind, WireMediaFrame},
};
use wechat_calls::audio::AudioFormat;

const MAX_ID_LEN: usize = 256;
const MAX_REQUEST_ID_LEN: usize = 128;
const MAX_CAMERA_ID_LEN: usize = 256;
const MAX_INVITEES: usize = 100;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const ATTACH_TIMEOUT: Duration = Duration::from_secs(30);
const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const PREWARM_DEADLINE: Duration = Duration::from_secs(8);
const MAX_PENDING_TRACK_EVENTS: usize = 64;
const SELF_VIEW_MIN_INTERVAL: Duration = Duration::from_millis(66);
const VIDEO_ACK_TIMEOUT: Duration = Duration::from_millis(1500);
const LEVEL_INTERVAL: Duration = Duration::from_millis(80);
const BINARY_FRAME_REMOTE: u8 = 1;
const BINARY_FRAME_LOCAL: u8 = 2;

/// Packet pushed from an account's native call actor to the WebView.
#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum DesktopCallPacket {
    Event {
        event: Value,
    },
    TracksSynced {
        tracks: Vec<CallTrack>,
    },
    RemoteFrame {
        #[serde(rename = "trackId")]
        track_id: u32,
        #[serde(rename = "participantId", skip_serializing_if = "Option::is_none")]
        participant_id: Option<String>,
        #[serde(rename = "rotationDegrees")]
        rotation_degrees: u16,
        jpeg: String,
    },
    LocalJpeg {
        jpeg: String,
    },
    TrackCleared {
        #[serde(rename = "trackId")]
        track_id: u32,
    },
    Levels {
        #[serde(rename = "micLevel")]
        mic_level: f32,
        #[serde(rename = "speakerLevel")]
        speaker_level: f32,
        #[serde(rename = "trackLevels")]
        track_levels: BTreeMap<u32, f32>,
    },
    MediaError {
        code: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    OsCallAlert {
        #[serde(rename = "callId")]
        call_id: Option<String>,
    },
    Disconnected {
        code: String,
    },
}

/// Packet pushed from the standalone pre-call camera preview to the WebView.
#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum DesktopPreviewPacket {
    Frame { jpeg: String },
    Ended,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSelection {
    #[serde(default)]
    pub input_device_id: Option<String>,
    #[serde(default)]
    pub output_device_id: Option<String>,
    #[serde(default)]
    pub camera_device_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallDeviceDto {
    pub id: String,
    pub label: String,
    pub kind: &'static str,
    pub is_default: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallDevicesSnapshotDto {
    pub audio_inputs: Vec<CallDeviceDto>,
    pub audio_outputs: Vec<CallDeviceDto>,
    pub video_inputs: Vec<CallDeviceDto>,
    pub permission_state: &'static str,
    pub supports_output_selection: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallConnectResponse {
    pub session_id: u64,
    pub hello: Value,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallStartResponse {
    pub call_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialOptions {
    pub call_type: CallType,
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub camera_enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinOptions {
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub camera_enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerOptions {
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub camera_enabled: Option<bool>,
}

#[derive(Default)]
pub struct CallManager {
    next_session: AtomicU64,
    preview_gen: AtomicU64,
    root_cancel: CancellationToken,
    accounts: Mutex<HashMap<String, AccountHandle>>,
    preview: Arc<Mutex<PreviewState>>,
}

struct AccountHandle {
    session_id: u64,
    connection_id: String,
    cancel: CancellationToken,
    tx: mpsc::UnboundedSender<ActorRequest>,
    task: tauri::async_runtime::JoinHandle<()>,
}

struct PreviewSession {
    generation: u64,
    cancel: CancellationToken,
    flow: Arc<PreviewFlowControl>,
    task: tauri::async_runtime::JoinHandle<()>,
}

#[derive(Default)]
struct PreviewState {
    current: Option<PreviewSession>,
    retiring: Option<(u64, watch::Receiver<bool>)>,
}

struct VisibilityTracker {
    visible: bool,
    last_seq: u64,
}

impl VisibilityTracker {
    fn new(visible: bool) -> Self {
        Self {
            visible,
            last_seq: 0,
        }
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    /// Apply a visibility update. When `seq` is provided, stale updates (`seq <= last_seq`)
    /// are ignored so out-of-order async Tauri invokes cannot leave video stuck hidden.
    /// Returns `Some(became_visible)` if applied, or `None` if ignored as stale.
    fn apply(&mut self, visible: bool, seq: Option<u64>) -> Option<bool> {
        if let Some(seq) = seq {
            if seq <= self.last_seq {
                return None;
            }
            self.last_seq = seq;
        }
        let became_visible = !self.visible && visible;
        self.visible = visible;
        Some(became_visible)
    }
}

struct PreviewFlowState {
    visibility: VisibilityTracker,
    in_flight_since: Option<Instant>,
}

/// Flow-control state shared between the local preview task and Tauri IPC ack/visibility commands.
struct PreviewFlowControl {
    state: std::sync::Mutex<PreviewFlowState>,
    notify: Notify,
}

impl PreviewFlowControl {
    fn new(visible: bool) -> Self {
        Self {
            state: std::sync::Mutex::new(PreviewFlowState {
                visibility: VisibilityTracker::new(visible),
                in_flight_since: None,
            }),
            notify: Notify::new(),
        }
    }

    fn ack(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.in_flight_since = None;
        }
        self.notify.notify_one();
    }

    fn set_visible(&self, visible: bool, seq: Option<u64>) {
        let should_wake = if let Ok(mut guard) = self.state.lock() {
            match guard.visibility.apply(visible, seq) {
                Some(true) => {
                    guard.in_flight_since = None;
                    true
                }
                Some(false) | None => false,
            }
        } else {
            false
        };
        if should_wake {
            self.notify.notify_one();
        }
    }

    /// Re-check visibility/credit right before sending a freshly captured frame so
    /// a `set_visible(false)` arriving while awaiting the camera cannot slip a frame through.
    fn try_claim_slot(&self, now: Instant) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        if !can_dispatch_video_batch(guard.visibility.is_visible(), guard.in_flight_since, now) {
            return false;
        }
        guard.in_flight_since = Some(now);
        true
    }

    async fn wait_for_slot(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let wait_dur = {
                let Ok(guard) = self.state.lock() else {
                    return;
                };
                let now = Instant::now();
                let visible = guard.visibility.is_visible();
                if can_dispatch_video_batch(visible, guard.in_flight_since, now) {
                    return;
                }
                if visible {
                    guard.in_flight_since.map(|since| {
                        VIDEO_ACK_TIMEOUT.saturating_sub(now.saturating_duration_since(since))
                    })
                } else {
                    None
                }
            };
            match wait_dur {
                Some(dur) => {
                    let _ = timeout(dur, notified).await;
                }
                None => {
                    notified.await;
                }
            }
        }
    }
}

type MediaReply = oneshot::Sender<Result<(), String>>;

struct AttachMediaRequest {
    call_id: String,
    call_type: CallType,
    initial_muted: bool,
    initial_camera_enabled: bool,
    devices: DeviceSelection,
    speaker_muted: bool,
    reply: MediaReply,
}

#[derive(Clone)]
struct EarlyOpenSpec {
    prewarm_audio: bool,
    early_camera: bool,
    devices: DeviceSelection,
}

enum ActorRequest {
    Command {
        command: CallCommand,
        early_open: Option<EarlyOpenSpec>,
        reply: oneshot::Sender<Result<OwnerResult, String>>,
    },
    AttachMedia(Box<AttachMediaRequest>),
    SetLocalMute {
        muted: bool,
    },
    SetSpeakerMuted {
        muted: bool,
    },
    SetLocalCamera {
        enabled: bool,
        reply: MediaReply,
    },
    SetEarlyCamera {
        call_id: String,
        enabled: bool,
        devices: DeviceSelection,
        reply: MediaReply,
    },
    SwitchDevices {
        selection: DeviceSelection,
        reply: MediaReply,
    },
    StopLocalMedia {
        call_id: Option<String>,
    },
    StopMedia {
        call_id: Option<String>,
    },
    VideoFrameAck,
    SetVideoVisible {
        visible: bool,
        seq: Option<u64>,
    },
}

impl CallManager {
    pub async fn stop_preview(&self) {
        self.stop_preview_if(None).await;
    }

    pub async fn stop_preview_if(&self, expected_generation: Option<u64>) {
        match expected_generation {
            Some(gen) => {
                let _ = self.preview_gen.compare_exchange(
                    gen,
                    gen.wrapping_add(1),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
            None => {
                self.preview_gen.fetch_add(1, Ordering::AcqRel);
            }
        }
        self.stop_preview_matching(|gen| {
            expected_generation.is_none_or(|expected| gen == expected)
        })
        .await;
    }

    async fn stop_preview_older_than(&self, min_generation: u64) {
        self.stop_preview_matching(|gen| gen < min_generation).await;
    }

    /// Cancel any matching preview session and wait (bounded by `TEARDOWN_TIMEOUT`)
    /// for FFmpeg teardown without holding the `preview` mutex across the wait.
    async fn stop_preview_matching(&self, matches: impl FnOnce(u64) -> bool) {
        let wait_done = {
            let mut guard = self.preview.lock().await;
            if guard
                .current
                .as_ref()
                .is_some_and(|preview| matches(preview.generation))
            {
                let preview = guard.current.take().expect("checked above");
                let gen = preview.generation;
                preview.cancel.cancel();
                let prev_retiring = guard.retiring.as_ref().map(|(_, rx)| rx.clone());
                let (done_tx, done_rx) = watch::channel(false);
                guard.retiring = Some((gen, done_rx.clone()));
                let preview_slot = self.preview.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(mut prev) = prev_retiring {
                        let _ = timeout(TEARDOWN_TIMEOUT, prev.wait_for(|&done| done)).await;
                    }
                    let _ = timeout(TEARDOWN_TIMEOUT, preview.task).await;
                    let _ = done_tx.send(true);
                    let mut state = preview_slot.lock().await;
                    if state.retiring.as_ref().is_some_and(|(id, _)| *id == gen) {
                        state.retiring = None;
                    }
                });
                Some(done_rx)
            } else {
                guard.retiring.as_ref().map(|(_, rx)| rx.clone())
            }
        };
        if let Some(mut done_rx) = wait_done {
            let _ = timeout(TEARDOWN_TIMEOUT, done_rx.wait_for(|&done| done)).await;
        }
    }

    pub async fn disconnect_account(
        &self,
        connection_id: &str,
        account_id: &str,
        session_id: Option<u64>,
    ) {
        let removed = {
            let mut accounts = self.accounts.lock().await;
            let matches = accounts.get(account_id).is_some_and(|handle| {
                handle.connection_id == connection_id
                    && session_id.is_none_or(|expected| handle.session_id == expected)
            });
            if matches {
                accounts.remove(account_id)
            } else {
                None
            }
        };
        if let Some(handle) = removed {
            handle.cancel.cancel();
            let _ = timeout(Duration::from_secs(4), handle.task).await;
        }
    }

    /// Tear down all active call sessions and camera previews (called on hub switch,
    /// disconnect, local hub reconfiguration, or app shutdown).
    pub async fn shutdown_all(&self) {
        self.stop_preview().await;
        let drained: Vec<AccountHandle> = {
            let mut accounts = self.accounts.lock().await;
            accounts.drain().map(|(_, handle)| handle).collect()
        };
        for handle in &drained {
            handle.cancel.cancel();
        }
        for handle in drained {
            let _ = timeout(Duration::from_secs(4), handle.task).await;
        }
    }

    /// Lock-free immediate cancellation for `RunEvent::Exit` (macOS Dock Quit / OS shutdown)
    /// so active FFmpeg capture/self-view subprocesses are signalled to exit immediately.
    pub fn cancel_now(&self) {
        self.preview_gen.fetch_add(1, Ordering::AcqRel);
        self.root_cancel.cancel();
    }

    async fn sender(
        &self,
        connection_id: &str,
        account_id: &str,
    ) -> Result<mpsc::UnboundedSender<ActorRequest>, String> {
        let accounts = self.accounts.lock().await;
        let handle = accounts
            .get(account_id)
            .filter(|handle| handle.connection_id == connection_id)
            .ok_or_else(|| "not_connected".to_string())?;
        Ok(handle.tx.clone())
    }
}

pub(crate) fn resolve_ffmpeg(binaries: &Path) -> Option<PathBuf> {
    hub::executable(binaries, "ffmpeg")
        .ok()
        .or_else(|| video::find_ffmpeg(None))
}

fn validate_account_id(account_id: &str) -> Result<(), String> {
    if account_id.is_empty()
        || account_id.len() > 128
        || !account_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    {
        return Err("Invalid account identity".into());
    }
    Ok(())
}

fn validate_non_empty_id(value: &str, label: &str, max_len: usize) -> Result<(), String> {
    if value.is_empty() || value.len() > max_len || value.chars().any(char::is_control) {
        return Err(format!("Invalid {label}"));
    }
    Ok(())
}

/// Strictly validate an IPC camera device identifier syntactically per target OS.
/// Never allows `file:`, `test`, flags, arbitrary paths, or AVFoundation audio/screen syntax.
fn validate_camera_id_syntax(camera_id: Option<&str>) -> Result<CameraSource, String> {
    let Some(raw) = camera_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(CameraSource::Auto);
    };
    if raw.len() > MAX_CAMERA_ID_LEN
        || raw.chars().any(char::is_control)
        || raw.starts_with('-')
        || raw.eq_ignore_ascii_case("off")
        || raw.eq_ignore_ascii_case("none")
        || raw.eq_ignore_ascii_case("test")
        || raw.to_ascii_lowercase().starts_with("file:")
    {
        return Err("Invalid camera device".into());
    }
    #[cfg(target_os = "linux")]
    {
        let Some(suffix) = raw.strip_prefix("/dev/video") else {
            return Err("Invalid camera device".into());
        };
        if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err("Invalid camera device".into());
        }
    }
    #[cfg(target_os = "macos")]
    {
        if !raw.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err("Invalid camera device".into());
        }
    }
    #[cfg(target_os = "windows")]
    {
        if raw.contains(':') || raw.contains('"') || raw.contains('\\') || raw.contains('/') {
            return Err("Invalid camera device".into());
        }
    }
    Ok(CameraSource::Device(raw.to_owned()))
}

/// Validate a camera identifier against the OS camera enumeration before spawning FFmpeg
/// (critical on macOS where AVFoundation screen-capture sources also have numeric indices).
fn resolve_verified_camera_source(
    camera_id: Option<&str>,
    ffmpeg: Option<&Path>,
) -> Result<CameraSource, String> {
    let source = validate_camera_id_syntax(camera_id)?;
    if let CameraSource::Device(ref id) = source {
        let contains_id =
            |cameras: Vec<video::CameraDevice>| cameras.iter().any(|camera| camera.id == *id);
        #[cfg(target_os = "macos")]
        let available = contains_id(video::list_cameras_fresh_with_ffmpeg(ffmpeg));
        #[cfg(not(target_os = "macos"))]
        let available = contains_id(video::list_cameras_with_ffmpeg(ffmpeg))
            || contains_id(video::list_cameras_fresh_with_ffmpeg(ffmpeg));
        if !available {
            return Err("camera_unavailable".into());
        }
    }
    Ok(source)
}

fn sanitize_device_id(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|id| {
            !id.is_empty() && id.len() <= MAX_CAMERA_ID_LEN && !id.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

fn map_connect_error(error: &anyhow::Error) -> String {
    if let Some(CallClientError::SocketRejected { status }) =
        error.downcast_ref::<CallClientError>()
    {
        if matches!(*status, 401 | 403) {
            return "forbidden".into();
        }
        return format!("socket_rejected_{status}");
    }
    error.to_string()
}

fn sanitized_event_value(event: &CallEvent) -> Result<Value> {
    let json = event_json(event)?;
    Ok(serde_json::from_str(&json)?)
}

fn all_media_tracks(media: &MediaClient) -> Vec<CallTrack> {
    let mut tracks = Vec::with_capacity(
        1 + usize::from(media.video_send_track.is_some())
            + media.receive.track_count()
            + media.receive_video.tracks().len(),
    );
    tracks.push(media.send_track.clone());
    if let Some(video_send) = &media.video_send_track {
        tracks.push(video_send.clone());
    }
    tracks.extend(media.receive.tracks().cloned());
    tracks.extend(
        media
            .receive_video
            .tracks()
            .values()
            .map(|entry| entry.track.clone()),
    );
    tracks
}

/// Drop blocking video subprocesses (`LocalCameraCapture`) off Tokio worker threads.
async fn stop_video_handle(video: Option<LocalCameraCapture>) {
    if video.is_none() {
        return;
    }
    let _ = timeout(
        TEARDOWN_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            drop(video);
        }),
    )
    .await;
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QuantizedLevels {
    mic: u8,
    speaker: u8,
    tracks: BTreeMap<u32, u8>,
}

impl QuantizedLevels {
    fn from_normalized(mic: f32, speaker: f32, tracks: &BTreeMap<u32, f32>) -> Self {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 50.0).round() as u8;
        Self {
            mic: q(mic),
            speaker: q(speaker),
            tracks: tracks.iter().map(|(&id, &v)| (id, q(v))).collect(),
        }
    }
}

fn encode_binary_remote_frame(
    track_id: u32,
    participant_id: Option<&str>,
    rotation_degrees: u16,
    jpeg: &[u8],
) -> Option<Vec<u8>> {
    if jpeg.is_empty() {
        return None;
    }
    let participant = participant_id.unwrap_or("").as_bytes();
    let participant_len = u16::try_from(participant.len()).ok()?;
    let rotation_code: u8 = match rotation_degrees {
        90 => 1,
        180 => 2,
        270 => 3,
        _ => 0,
    };
    let mut out = Vec::with_capacity(8 + participant.len() + jpeg.len());
    out.push(BINARY_FRAME_REMOTE);
    out.push(rotation_code);
    out.extend_from_slice(&track_id.to_le_bytes());
    out.extend_from_slice(&participant_len.to_le_bytes());
    out.extend_from_slice(participant);
    out.extend_from_slice(jpeg);
    Some(out)
}

fn encode_binary_local_jpeg(jpeg: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + jpeg.len());
    out.push(BINARY_FRAME_LOCAL);
    out.extend_from_slice(jpeg);
    out
}

fn can_dispatch_video_batch(
    video_visible: bool,
    in_flight_since: Option<Instant>,
    now: Instant,
) -> bool {
    if !video_visible {
        return false;
    }
    in_flight_since.is_none_or(|since| now.saturating_duration_since(since) >= VIDEO_ACK_TIMEOUT)
}

struct ActiveMediaState {
    call_id: String,
    call_type: CallType,
    media: MediaClient,
    audio_format: AudioFormat,
    local_audio: Option<LocalAudio>,
    local_video: Option<LocalCameraCapture>,
    video_gen: u64,
    active_camera_id: Option<String>,
    active_video_format: Option<CallVideoFormat>,
    devices: DeviceSelection,
    muted: bool,
    camera_enabled: bool,
    speaker_muted: bool,
    local_media_stopped: bool,
    mic_level: SignalLevel,
    speaker_level: SignalLevel,
    track_levels: BTreeMap<u32, SignalLevel>,
    last_sent_levels: Option<QuantizedLevels>,
    last_local_jpeg: Option<Instant>,
    pending_local_jpeg: Option<Vec<u8>>,
    video_visible: bool,
    video_in_flight_since: Option<Instant>,
}

impl ActiveMediaState {
    fn flush_video_frames(
        &mut self,
        channel: &Channel<DesktopCallPacket>,
        video_channel: Option<&Channel<InvokeResponseBody>>,
    ) {
        let now = Instant::now();
        if !can_dispatch_video_batch(self.video_visible, self.video_in_flight_since, now) {
            return;
        }
        let remote_frames = self.media.receive_video.drain_raw_frames();
        let local_jpeg = if self.pending_local_jpeg.is_some()
            && self
                .last_local_jpeg
                .is_none_or(|prev| now.saturating_duration_since(prev) >= SELF_VIEW_MIN_INTERVAL)
        {
            self.last_local_jpeg = Some(now);
            self.pending_local_jpeg.take()
        } else {
            None
        };
        if remote_frames.is_empty() && local_jpeg.is_none() {
            return;
        }
        self.video_in_flight_since = Some(now);
        for frame in remote_frames {
            if let Some(vch) = video_channel {
                if let Some(raw) = encode_binary_remote_frame(
                    frame.track_id,
                    frame.participant_id.as_deref(),
                    frame.rotation_degrees,
                    &frame.jpeg,
                ) {
                    let _ = vch.send(InvokeResponseBody::Raw(raw));
                    continue;
                }
            }
            let _ = channel.send(DesktopCallPacket::RemoteFrame {
                track_id: frame.track_id,
                participant_id: frame.participant_id,
                rotation_degrees: frame.rotation_degrees,
                jpeg: STANDARD.encode(&frame.jpeg),
            });
        }
        if let Some(jpeg) = local_jpeg {
            if let Some(vch) = video_channel {
                let _ = vch.send(InvokeResponseBody::Raw(encode_binary_local_jpeg(&jpeg)));
            } else {
                let _ = channel.send(DesktopCallPacket::LocalJpeg {
                    jpeg: STANDARD.encode(&jpeg),
                });
            }
        }
    }

    fn stop_local_audio(&mut self, audio_tasks: &mut AudioTasks) {
        self.local_media_stopped = true;
        audio_tasks.retire_audio(self.local_audio.take());
        self.mic_level.reset();
        self.speaker_level.reset();
    }

    fn video_track_is_active(&self) -> bool {
        matches!(
            self.media.video_send_track.as_ref(),
            Some(CallTrack::Video { active: true, .. })
        )
    }

    fn close(mut self, audio_tasks: &mut AudioTasks) {
        self.stop_local_audio(audio_tasks);
        if let Some(video) = self.local_video.take() {
            tokio::spawn(stop_video_handle(Some(video)));
        }
        let mut socket = self.media.socket;
        tokio::spawn(async move {
            let _ = timeout(Duration::from_secs(2), socket.close(None)).await;
        });
    }
}

async fn resolve_active_endpoint(
    state: &Desktop,
    connection_id: &str,
    account_id: &str,
) -> Result<CallEndpoint, String> {
    validate_account_id(account_id)?;
    let active = {
        let inner = state.inner.lock().await;
        inner
            .active
            .clone()
            .filter(|active| active.connection.id == connection_id)
            .ok_or_else(|| "Reconnect to the selected hub".to_string())?
    };
    let base =
        crate::config::endpoint(&active.connection.endpoint).map_err(|_| "Invalid hub address")?;
    Ok(CallEndpoint {
        http: active.http.clone(),
        base,
        token: active.key.as_str().to_owned(),
        account: account_id.to_owned(),
    })
}

async fn send_actor_command(
    tx: &mpsc::UnboundedSender<ActorRequest>,
    command: CallCommand,
) -> Result<OwnerResult, String> {
    send_actor_command_with_early_open(tx, command, None).await
}

async fn send_actor_command_with_early_open(
    tx: &mpsc::UnboundedSender<ActorRequest>,
    command: CallCommand,
    early_open: Option<EarlyOpenSpec>,
) -> Result<OwnerResult, String> {
    let (reply_tx, reply_rx) = oneshot::channel();
    tx.send(ActorRequest::Command {
        command,
        early_open,
        reply: reply_tx,
    })
    .map_err(|_| "not_connected".to_string())?;
    match timeout(COMMAND_TIMEOUT, reply_rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err("closed".into()),
        Err(_) => Err("outcome_unknown".into()),
    }
}

fn audio_options(devices: &DeviceSelection) -> AudioDeviceOptions {
    AudioDeviceOptions {
        input_device: sanitize_device_id(devices.input_device_id.as_deref()),
        output_device: sanitize_device_id(devices.output_device_id.as_deref()),
    }
}

struct PendingKeyframeTask {
    call_id: String,
    video_gen: u64,
    handle: tokio::task::JoinHandle<(LocalCameraCapture, Result<()>)>,
}

struct PendingCameraStartTask {
    call_id: String,
    video_gen: u64,
    camera_device_id: Option<String>,
    format: CallVideoFormat,
    cancel: CancellationToken,
    handle: tokio::task::JoinHandle<Result<LocalCameraCapture>>,
    replies: Vec<MediaReply>,
}

enum EarlyCameraState {
    Opening {
        cancel: CancellationToken,
        handle: tokio::task::JoinHandle<Result<LocalCameraCapture>>,
    },
    Ready(Box<LocalCameraCapture>),
}

struct EarlyCamera {
    request_id: Option<String>,
    call_id: Option<String>,
    camera_device_id: Option<String>,
    deadline: Option<tokio::time::Instant>,
    state: EarlyCameraState,
    last_local_jpeg: Option<Instant>,
    pending_local_jpeg: Option<Vec<u8>>,
    video_in_flight_since: Option<Instant>,
}

impl EarlyCamera {
    fn try_recv_self_view(&self) -> Option<Vec<u8>> {
        match &self.state {
            EarlyCameraState::Ready(capture) => capture.try_recv_self_view(),
            EarlyCameraState::Opening { .. } => None,
        }
    }

    fn flush_self_view(
        &mut self,
        video_visible: bool,
        channel: &Channel<DesktopCallPacket>,
        video_channel: Option<&Channel<InvokeResponseBody>>,
    ) {
        if let EarlyCameraState::Ready(capture) = &self.state {
            if let Some(jpeg) = capture.try_recv_self_view() {
                self.pending_local_jpeg = Some(jpeg);
            }
        }
        let now = Instant::now();
        if !can_dispatch_video_batch(video_visible, self.video_in_flight_since, now) {
            return;
        }
        let local_jpeg = if self.pending_local_jpeg.is_some()
            && self
                .last_local_jpeg
                .is_none_or(|prev| now.saturating_duration_since(prev) >= SELF_VIEW_MIN_INTERVAL)
        {
            self.last_local_jpeg = Some(now);
            self.pending_local_jpeg.take()
        } else {
            None
        };
        if let Some(jpeg) = local_jpeg {
            self.video_in_flight_since = Some(now);
            if let Some(vch) = video_channel {
                let _ = vch.send(InvokeResponseBody::Raw(encode_binary_local_jpeg(&jpeg)));
            } else {
                let _ = channel.send(DesktopCallPacket::LocalJpeg {
                    jpeg: STANDARD.encode(&jpeg),
                });
            }
        }
    }
}

fn spawn_stage1_camera(
    camera_id: Option<String>,
    ffmpeg: Option<PathBuf>,
    retire: Option<tokio::task::JoinHandle<()>>,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<Result<LocalCameraCapture>> {
    tokio::spawn(async move {
        if let Some(retire) = retire {
            let _ = retire.await;
        }
        tokio::task::spawn_blocking(move || {
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            let source = resolve_verified_camera_source(camera_id.as_deref(), ffmpeg.as_deref())
                .map_err(|message| anyhow::anyhow!(message))?;
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            LocalCameraCapture::start(&source, 640, 480, 15, ffmpeg.as_deref())
        })
        .await
        .context("camera capture task panicked")?
    })
}

fn spawn_stage1_and_encoder(
    camera_id: Option<String>,
    format: CallVideoFormat,
    ffmpeg: Option<PathBuf>,
    retire: Option<tokio::task::JoinHandle<()>>,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<Result<LocalCameraCapture>> {
    tokio::spawn(async move {
        if let Some(retire) = retire {
            let _ = retire.await;
        }
        tokio::task::spawn_blocking(move || {
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            let source = resolve_verified_camera_source(camera_id.as_deref(), ffmpeg.as_deref())
                .map_err(|message| anyhow::anyhow!(message))?;
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            let mut capture = LocalCameraCapture::start(&source, 640, 480, 15, ffmpeg.as_deref())?;
            if cancel.is_cancelled() {
                drop(capture);
                anyhow::bail!("camera startup superseded");
            }
            capture.attach_encoder(format)?;
            Ok(capture)
        })
        .await
        .context("camera capture task panicked")?
    })
}

fn spawn_attach_encoder_on_capture(
    mut capture: LocalCameraCapture,
    format: CallVideoFormat,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<Result<LocalCameraCapture>> {
    tokio::spawn(async move {
        tokio::task::spawn_blocking(move || {
            if cancel.is_cancelled() {
                drop(capture);
                anyhow::bail!("camera startup superseded");
            }
            match capture.attach_encoder(format) {
                Ok(()) => Ok(capture),
                Err(error) => {
                    drop(capture);
                    Err(error)
                }
            }
        })
        .await
        .context("camera encoder attach task panicked")?
    })
}

fn spawn_attach_encoder_on_opening(
    opening: tokio::task::JoinHandle<Result<LocalCameraCapture>>,
    format: CallVideoFormat,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<Result<LocalCameraCapture>> {
    tokio::spawn(async move {
        let mut capture = opening.await.context("early camera startup panicked")??;
        tokio::task::spawn_blocking(move || {
            if cancel.is_cancelled() {
                drop(capture);
                anyhow::bail!("camera startup superseded");
            }
            match capture.attach_encoder(format) {
                Ok(()) => Ok(capture),
                Err(error) => {
                    drop(capture);
                    Err(error)
                }
            }
        })
        .await
        .context("camera encoder attach task panicked")?
    })
}

#[derive(Default)]
struct CameraTasks {
    starting: Option<PendingCameraStartTask>,
    keyframe: Option<PendingKeyframeTask>,
    retiring: Option<tokio::task::JoinHandle<()>>,
}

impl CameraTasks {
    fn retire_capture(&mut self, capture: Option<LocalCameraCapture>) {
        let Some(capture) = capture else {
            return;
        };
        let prev = self.retiring.take();
        self.retiring = Some(tokio::spawn(async move {
            if let Some(prev) = prev {
                let _ = prev.await;
            }
            stop_video_handle(Some(capture)).await;
        }));
    }

    fn retire_early(&mut self, early: Option<EarlyCamera>) {
        let Some(early) = early else {
            return;
        };
        match early.state {
            EarlyCameraState::Ready(capture) => self.retire_capture(Some(*capture)),
            EarlyCameraState::Opening { cancel, handle } => {
                cancel.cancel();
                let prev = self.retiring.take();
                self.retiring = Some(tokio::spawn(async move {
                    if let Some(prev) = prev {
                        let _ = prev.await;
                    }
                    if let Ok(Ok(capture)) = handle.await {
                        stop_video_handle(Some(capture)).await;
                    }
                }));
            }
        }
    }

    fn start_early(
        &mut self,
        request_id: Option<String>,
        call_id: Option<String>,
        camera_device_id: Option<String>,
        deadline: Option<tokio::time::Instant>,
        ffmpeg: Option<PathBuf>,
    ) -> EarlyCamera {
        let cancel = CancellationToken::new();
        let handle = spawn_stage1_camera(
            camera_device_id.clone(),
            ffmpeg,
            self.retiring.take(),
            cancel.clone(),
        );
        EarlyCamera {
            request_id,
            call_id,
            camera_device_id,
            deadline,
            state: EarlyCameraState::Opening { cancel, handle },
            last_local_jpeg: None,
            pending_local_jpeg: None,
            video_in_flight_since: None,
        }
    }

    fn stop(&mut self, state: Option<&mut ActiveMediaState>) {
        let mut capture = if let Some(state) = state {
            state.video_gen = state.video_gen.wrapping_add(1);
            state.active_camera_id = None;
            state.active_video_format = None;
            state.pending_local_jpeg = None;
            state.local_video.take()
        } else {
            None
        };
        let starting = self.starting.take().map(|task| {
            task.cancel.cancel();
            for reply in task.replies {
                let _ = reply.send(Err("superseded".into()));
            }
            task.handle
        });
        let keyframe = self.keyframe.take();
        if starting.is_none() && keyframe.is_none() && capture.is_none() {
            return;
        }

        // Never abort a running blocking task and lose its camera handle. Retire
        // it off the actor, and let the next startup wait for the device there.
        let retiring = self.retiring.take();
        self.retiring = Some(tokio::spawn(async move {
            if let Some(retiring) = retiring {
                let _ = retiring.await;
            }
            if let Some(handle) = starting {
                if let Ok(Ok(video)) = handle.await {
                    capture = Some(video);
                }
            }
            if let Some(task) = keyframe {
                if let Ok((video, _)) = task.handle.await {
                    capture = Some(video);
                }
            }
            stop_video_handle(capture).await;
        }));
    }

    fn start(
        &mut self,
        state: &mut ActiveMediaState,
        ffmpeg: Option<PathBuf>,
        replacing_device: bool,
        reply: Option<MediaReply>,
    ) {
        let format = state
            .media
            .video_send_track
            .as_ref()
            .filter(|_| {
                !state.local_media_stopped && state.camera_enabled && state.video_track_is_active()
            })
            .and_then(CallTrack::video_format);
        let Some(format) = format else {
            self.stop(Some(state));
            if let Some(reply) = reply {
                let _ = reply.send(Ok(()));
            }
            return;
        };
        let desired_camera_id = state.devices.camera_device_id.clone();
        if !replacing_device {
            if let Some(task) = self.starting.as_mut().filter(|task| {
                task.call_id == state.call_id
                    && task.format == format
                    && task.camera_device_id == desired_camera_id
            }) {
                task.replies.retain(|r| !r.is_closed());
                if let Some(reply) = reply {
                    task.replies.push(reply);
                }
                return;
            }
            if state.active_video_format == Some(format)
                && state.active_camera_id == desired_camera_id
                && (state.local_video.is_some()
                    || self.keyframe.as_ref().is_some_and(|k| {
                        k.call_id == state.call_id && k.video_gen == state.video_gen
                    }))
            {
                if let Some(reply) = reply {
                    let _ = reply.send(Ok(()));
                }
                return;
            }
            // If Stage 1 is already alive on the same camera, swap only Stage 2's
            // wire encoder off the actor thread so mid-call renegotiations never reopen the webcam.
            if state.active_camera_id == desired_camera_id
                && state
                    .local_video
                    .as_mut()
                    .is_some_and(LocalCameraCapture::is_camera_alive)
            {
                let capture = state.local_video.take().expect("checked above");
                self.stop(Some(state));
                let cancel = CancellationToken::new();
                let handle = spawn_attach_encoder_on_capture(capture, format, cancel.clone());
                self.starting = Some(PendingCameraStartTask {
                    call_id: state.call_id.clone(),
                    video_gen: state.video_gen,
                    camera_device_id: desired_camera_id,
                    format,
                    cancel,
                    handle,
                    replies: reply.into_iter().collect(),
                });
                return;
            }
        }
        self.stop(Some(state));
        let cancel = CancellationToken::new();
        let handle = spawn_stage1_and_encoder(
            desired_camera_id.clone(),
            format,
            ffmpeg,
            self.retiring.take(),
            cancel.clone(),
        );
        self.starting = Some(PendingCameraStartTask {
            call_id: state.call_id.clone(),
            video_gen: state.video_gen,
            camera_device_id: desired_camera_id,
            format,
            cancel,
            handle,
            replies: reply.into_iter().collect(),
        });
    }

    /// Seamlessly hand off an active or booting Stage 1 `EarlyCamera` into a newly
    /// attached connected call, attaching Stage 2 without reopening the webcam.
    /// When `state.camera_enabled` is true on a video call whose send track is not active
    /// yet (for example, dialed camera-off and toggled on while ringing before
    /// `syncCameraAfterConnect` activates the server track), a matching `EarlyCamera` is
    /// retained in `early_slot` so track activation can adopt it without reopening the webcam.
    fn adopt_early_or_start(
        &mut self,
        state: &mut ActiveMediaState,
        early_slot: &mut Option<EarlyCamera>,
        ffmpeg: Option<PathBuf>,
        reply: Option<MediaReply>,
    ) {
        let format = state
            .media
            .video_send_track
            .as_ref()
            .filter(|_| {
                !state.local_media_stopped && state.camera_enabled && state.video_track_is_active()
            })
            .and_then(CallTrack::video_format);
        let Some(format) = format else {
            let waiting_for_track = !state.local_media_stopped
                && state.camera_enabled
                && state.call_type == CallType::Video
                && !state.video_track_is_active();
            let keep_early = waiting_for_track
                && early_slot.as_ref().is_some_and(|early| {
                    early
                        .call_id
                        .as_deref()
                        .is_none_or(|id| id == state.call_id)
                        && early.camera_device_id == state.devices.camera_device_id
                });
            if !keep_early {
                self.retire_early(early_slot.take());
            }
            self.stop(Some(state));
            if let Some(reply) = reply {
                let _ = reply.send(Ok(()));
            }
            return;
        };
        let Some(early) = early_slot.take() else {
            self.start(state, ffmpeg, false, reply);
            return;
        };
        let matches_call = early
            .call_id
            .as_deref()
            .is_none_or(|id| id == state.call_id);
        let matches_device = early.camera_device_id == state.devices.camera_device_id;
        if !matches_call || !matches_device {
            self.retire_early(Some(early));
            self.start(state, ffmpeg, false, reply);
            return;
        }
        match early.state {
            EarlyCameraState::Ready(mut capture) => {
                if capture.is_camera_alive() {
                    state.local_video = Some(*capture);
                    state.active_camera_id = early.camera_device_id;
                    state.last_local_jpeg = early.last_local_jpeg;
                    self.start(state, ffmpeg, false, reply);
                } else {
                    self.retire_capture(Some(*capture));
                    self.start(state, ffmpeg, false, reply);
                }
            }
            EarlyCameraState::Opening { cancel, handle } => {
                self.stop(Some(state));
                let attach_handle = spawn_attach_encoder_on_opening(handle, format, cancel.clone());
                self.starting = Some(PendingCameraStartTask {
                    call_id: state.call_id.clone(),
                    video_gen: state.video_gen,
                    camera_device_id: early.camera_device_id,
                    format,
                    cancel,
                    handle: attach_handle,
                    replies: reply.into_iter().collect(),
                });
            }
        }
    }
}

struct PendingAudioSwitchTask {
    cancel: CancellationToken,
    handle: tokio::task::JoinHandle<Result<LocalAudio>>,
    reply: MediaReply,
}

#[derive(Default)]
struct AudioTasks {
    switching: Option<PendingAudioSwitchTask>,
    retiring: Option<tokio::task::JoinHandle<()>>,
}

impl AudioTasks {
    fn retire_audio(&mut self, audio: Option<LocalAudio>) {
        let Some(mut audio) = audio else {
            return;
        };
        let prev = self.retiring.take();
        self.retiring = Some(tokio::spawn(async move {
            if let Some(prev) = prev {
                let _ = prev.await;
            }
            let _ = timeout(TEARDOWN_TIMEOUT, audio.stop()).await;
        }));
    }

    fn retire_opening(&mut self, handle: tokio::task::JoinHandle<Result<LocalAudio>>) {
        let prev = self.retiring.take();
        self.retiring = Some(tokio::spawn(async move {
            if let Some(prev) = prev {
                let _ = prev.await;
            }
            // Do not apply the short 3 s teardown cap to LocalAudio::open, which has its own
            // 12 s startup bound; otherwise a slow Bluetooth handoff could overlap the next open.
            if let Ok(Ok(mut audio)) = handle.await {
                let _ = timeout(TEARDOWN_TIMEOUT, audio.stop()).await;
            }
        }));
    }

    fn cancel_switch(&mut self, err: &str) {
        let Some(task) = self.switching.take() else {
            return;
        };
        task.cancel.cancel();
        let _ = task.reply.send(Err(err.into()));
        self.retire_opening(task.handle);
    }

    fn start_switch(
        &mut self,
        old_audio: Option<LocalAudio>,
        opts: AudioDeviceOptions,
        reply: MediaReply,
    ) {
        self.cancel_switch("superseded");
        self.retire_audio(old_audio);
        let prev = self.retiring.take();
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let handle = tokio::spawn(async move {
            if let Some(prev) = prev {
                let _ = prev.await;
            }
            anyhow::ensure!(!task_cancel.is_cancelled(), "audio switch superseded");
            let mut audio = LocalAudio::open(&opts).await?;
            if task_cancel.is_cancelled() {
                let _ = timeout(TEARDOWN_TIMEOUT, audio.stop()).await;
                anyhow::bail!("audio switch superseded");
            }
            Ok(audio)
        });
        self.switching = Some(PendingAudioSwitchTask {
            cancel,
            handle,
            reply,
        });
    }

    async fn wait_retiring(&mut self) {
        if let Some(retiring) = self.retiring.take() {
            let _ = timeout(TEARDOWN_TIMEOUT, retiring).await;
        }
    }
}

enum WarmAudio {
    Opening {
        cancel: CancellationToken,
        handle: tokio::task::JoinHandle<Result<LocalAudio>>,
    },
    Ready(LocalAudio),
}

struct PrewarmAudio {
    request_id: String,
    call_id: Option<String>,
    deadline: Option<tokio::time::Instant>,
    opts: AudioDeviceOptions,
    audio: WarmAudio,
}

impl PrewarmAudio {
    fn start(
        request_id: String,
        call_id: Option<String>,
        opts: AudioDeviceOptions,
        deadline: Option<tokio::time::Instant>,
        audio_tasks: &mut AudioTasks,
    ) -> Self {
        let prev = audio_tasks.retiring.take();
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let open_opts = opts.clone();
        let handle = tokio::spawn(async move {
            if let Some(prev) = prev {
                let _ = prev.await;
            }
            anyhow::ensure!(!task_cancel.is_cancelled(), "audio prewarm cancelled");
            let mut audio = LocalAudio::open(&open_opts).await?;
            if task_cancel.is_cancelled() {
                let _ = timeout(TEARDOWN_TIMEOUT, audio.stop()).await;
                anyhow::bail!("audio prewarm cancelled");
            }
            Ok(audio)
        });
        Self {
            request_id,
            call_id,
            deadline,
            opts,
            audio: WarmAudio::Opening { cancel, handle },
        }
    }

    fn stop(warm: Option<Self>, audio_tasks: &mut AudioTasks) {
        let Some(warm) = warm else {
            return;
        };
        match warm.audio {
            WarmAudio::Ready(audio) => audio_tasks.retire_audio(Some(audio)),
            WarmAudio::Opening { cancel, handle } => {
                cancel.cancel();
                audio_tasks.retire_opening(handle);
            }
        }
    }

    fn take_matching(
        slot: &mut Option<Self>,
        call_id: &str,
        opts: &AudioDeviceOptions,
        audio_tasks: &mut AudioTasks,
    ) -> Option<WarmAudio> {
        let warm = slot.take()?;
        if warm.opts == *opts && warm.call_id.as_deref().is_none_or(|id| id == call_id) {
            return Some(warm.audio);
        }
        Self::stop(Some(warm), audio_tasks);
        None
    }
}

struct AttachAudioStartup {
    cancel: CancellationToken,
    handle: Option<tokio::task::JoinHandle<Result<LocalAudio>>>,
    result: Option<Result<LocalAudio>>,
}

fn spawn_attach_audio(
    warm: Option<WarmAudio>,
    prev_retiring: Option<tokio::task::JoinHandle<()>>,
    opts: AudioDeviceOptions,
) -> AttachAudioStartup {
    match warm {
        Some(WarmAudio::Ready(audio)) => {
            if let Some(prev) = prev_retiring {
                let cancel = CancellationToken::new();
                let task_cancel = cancel.clone();
                let handle = tokio::spawn(async move {
                    let _ = prev.await;
                    if task_cancel.is_cancelled() {
                        let mut audio = audio;
                        let _ = timeout(TEARDOWN_TIMEOUT, audio.stop()).await;
                        anyhow::bail!("audio attach cancelled");
                    }
                    Ok(audio)
                });
                AttachAudioStartup {
                    cancel,
                    handle: Some(handle),
                    result: None,
                }
            } else {
                AttachAudioStartup {
                    cancel: CancellationToken::new(),
                    handle: None,
                    result: Some(Ok(audio)),
                }
            }
        }
        Some(WarmAudio::Opening { cancel, handle }) => {
            if let Some(prev) = prev_retiring {
                let task_cancel = cancel.clone();
                let chained = tokio::spawn(async move {
                    let _ = prev.await;
                    let mut audio = handle.await.context("audio startup task panicked")??;
                    if task_cancel.is_cancelled() {
                        let _ = timeout(TEARDOWN_TIMEOUT, audio.stop()).await;
                        anyhow::bail!("audio attach cancelled");
                    }
                    Ok(audio)
                });
                AttachAudioStartup {
                    cancel,
                    handle: Some(chained),
                    result: None,
                }
            } else {
                AttachAudioStartup {
                    cancel,
                    handle: Some(handle),
                    result: None,
                }
            }
        }
        None => {
            let cancel = CancellationToken::new();
            let task_cancel = cancel.clone();
            let handle = tokio::spawn(async move {
                if let Some(prev) = prev_retiring {
                    let _ = prev.await;
                }
                anyhow::ensure!(!task_cancel.is_cancelled(), "audio attach cancelled");
                let mut audio = LocalAudio::open(&opts).await?;
                if task_cancel.is_cancelled() {
                    let _ = timeout(TEARDOWN_TIMEOUT, audio.stop()).await;
                    anyhow::bail!("audio attach cancelled");
                }
                Ok(audio)
            });
            AttachAudioStartup {
                cancel,
                handle: Some(handle),
                result: None,
            }
        }
    }
}

enum AttachStep {
    Media(Box<Result<MediaClient>>),
    Audio(Result<LocalAudio>),
}

struct PendingAttachTask {
    request: Box<AttachMediaRequest>,
    audio_format: AudioFormat,
    media_handle: Option<AbortOnDropHandle<Result<MediaClient>>>,
    media_result: Option<Result<MediaClient>>,
    audio_cancel: CancellationToken,
    audio_handle: Option<tokio::task::JoinHandle<Result<LocalAudio>>>,
    audio_result: Option<Result<LocalAudio>>,
    switch: Option<(DeviceSelection, MediaReply)>,
    additional_replies: Vec<MediaReply>,
    pending_track_events: VecDeque<CallEvent>,
}

impl PendingAttachTask {
    fn has_pending_work(&self) -> bool {
        self.media_handle.is_some() || self.audio_handle.is_some()
    }

    async fn next_step(&mut self) -> AttachStep {
        tokio::select! {
            res = async { self.media_handle.as_mut().expect("checked").await }, if self.media_handle.is_some() => {
                self.media_handle = None;
                AttachStep::Media(Box::new(res.context("media attach task failed").and_then(|r| r)))
            }
            res = async { self.audio_handle.as_mut().expect("checked").await }, if self.audio_handle.is_some() => {
                self.audio_handle = None;
                AttachStep::Audio(res.context("audio attach task failed").and_then(|r| r))
            }
        }
    }

    fn buffer_track_event(&mut self, event: &CallEvent) {
        match event {
            CallEvent::TrackAdded { call_id, .. }
            | CallEvent::TrackUpdated { call_id, .. }
            | CallEvent::TrackRemoved { call_id, .. }
                if *call_id == self.request.call_id =>
            {
                if self.pending_track_events.len() == MAX_PENDING_TRACK_EVENTS {
                    self.pending_track_events.pop_front();
                }
                self.pending_track_events.push_back(event.clone());
            }
            _ => {}
        }
    }
}

fn cancel_attach(
    attaching: &mut Option<PendingAttachTask>,
    audio_tasks: &mut AudioTasks,
    outcome: Result<(), String>,
) {
    if let Some(task) = attaching.take() {
        drop(task.media_handle);
        if let Some(Ok(mut media)) = task.media_result {
            tokio::spawn(async move {
                let _ = timeout(Duration::from_secs(2), media.socket.close(None)).await;
            });
        }
        task.audio_cancel.cancel();
        if let Some(Ok(audio)) = task.audio_result {
            audio_tasks.retire_audio(Some(audio));
        }
        if let Some(handle) = task.audio_handle {
            audio_tasks.retire_opening(handle);
        }
        let replies = std::iter::once(task.request.reply)
            .chain(task.additional_replies)
            .chain(task.switch.map(|(_, reply)| reply));
        for reply in replies {
            let _ = reply.send(outcome.clone());
        }
    }
}

fn apply_receive_event(
    audio: &mut ReceiveAudio,
    video: &mut ReceiveVideo,
    call_id: &str,
    event: &CallEvent,
    channel: &Channel<DesktopCallPacket>,
) -> Option<u32> {
    let _ = audio.event(event, call_id);
    let video_changed = video.event(event, call_id);
    if let CallEvent::TrackRemoved {
        call_id: id,
        track_id,
        ..
    } = event
    {
        if id == call_id {
            if video_changed {
                let _ = channel.send(DesktopCallPacket::TrackCleared {
                    track_id: *track_id,
                });
            }
            return Some(*track_id);
        }
    }
    None
}

fn replay_pending_track_events(
    events: VecDeque<CallEvent>,
    audio: &mut ReceiveAudio,
    video: &mut ReceiveVideo,
    call_id: &str,
    channel: &Channel<DesktopCallPacket>,
) {
    for event in events {
        let _ = apply_receive_event(audio, video, call_id, &event, channel);
    }
}

struct PendingCommand {
    reply: oneshot::Sender<Result<OwnerResult, String>>,
    can_acquire_media: bool,
    target_call_id: Option<String>,
}

fn switch_media_devices(
    state: &mut ActiveMediaState,
    selection: DeviceSelection,
    reply: MediaReply,
    audio_tasks: &mut AudioTasks,
    camera: &mut CameraTasks,
    ffmpeg: Option<PathBuf>,
) {
    let opts = audio_options(&selection);
    let old_opts = audio_options(&state.devices);
    let audio_changed = opts != old_opts;
    let camera_changed = state.devices.camera_device_id != selection.camera_device_id;
    state.devices = selection;
    if state.local_media_stopped {
        let _ = reply.send(Ok(()));
        return;
    }

    let (audio_reply, audio_done) = oneshot::channel();
    let (camera_reply, camera_done) = oneshot::channel();
    if audio_changed {
        if state
            .local_audio
            .as_ref()
            .is_some_and(|audio| audio.options == opts)
        {
            audio_tasks.cancel_switch("superseded");
            let _ = audio_reply.send(Ok(()));
        } else {
            // Stop the old session before opening the replacement so two audio
            // sessions never contend for the same OS device.
            let old_audio = state.local_audio.take();
            audio_tasks.start_switch(old_audio, opts, audio_reply);
        }
    } else {
        let _ = audio_reply.send(Ok(()));
    }
    if camera_changed {
        camera.start(state, ffmpeg, true, Some(camera_reply));
    } else {
        let _ = camera_reply.send(Ok(()));
    }
    tokio::spawn(async move {
        let (audio, camera) = tokio::join!(audio_done, camera_done);
        let result = audio
            .unwrap_or_else(|_| Err("closed".into()))
            .and(camera.unwrap_or_else(|_| Err("closed".into())));
        let _ = reply.send(result);
    });
}

/// Runs one account's persistent Calls Protocol v3 control socket, pending command
/// correlations, early pre-connect media (audio pre-warm + Stage 1 ringing self-view),
/// and non-blocking connected media loop.
#[allow(clippy::too_many_arguments)]
async fn run_account_actor(
    endpoint: CallEndpoint,
    ffmpeg: Option<PathBuf>,
    mut control: ControlClient,
    mut requests: mpsc::UnboundedReceiver<ActorRequest>,
    channel: Channel<DesktopCallPacket>,
    video_channel: Option<Channel<InvokeResponseBody>>,
    initial_video_visible: bool,
    mut sounding_rx: watch::Receiver<HashMap<String, String>>,
    cancel: CancellationToken,
) {
    let mut pending: HashMap<String, PendingCommand> = HashMap::new();
    let mut owner_tokens: HashMap<String, String> = HashMap::new();
    let mut active_media: Option<ActiveMediaState> = None;
    let mut attaching: Option<PendingAttachTask> = None;
    let mut audio_tasks = AudioTasks::default();
    let mut prewarm: Option<PrewarmAudio> = None;
    let mut early_camera: Option<EarlyCamera> = None;
    let mut camera = CameraTasks::default();
    let mut video_visibility = VisibilityTracker::new(initial_video_visible);

    let mut last_sounding_call_id = sounding_rx
        .borrow_and_update()
        .get(&endpoint.account)
        .cloned();
    if last_sounding_call_id.is_some() {
        let _ = channel.send(DesktopCallPacket::OsCallAlert {
            call_id: last_sounding_call_id.clone(),
        });
    }

    let mut audio_tick = interval(Duration::from_millis(20));
    audio_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut level_tick = interval(LEVEL_INTERVAL);
    level_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let disconnect_code = loop {
        if cancel.is_cancelled() {
            break None;
        }
        let has_media = active_media.is_some();
        let has_keyframe_task = camera.keyframe.is_some();
        let has_camera_start = camera.starting.is_some();
        let has_attach = attaching.is_some();
        let has_audio_switch = audio_tasks.switching.is_some();
        let has_prewarm_opening = matches!(
            prewarm.as_ref().map(|w| &w.audio),
            Some(WarmAudio::Opening { .. })
        );
        let has_early_camera_opening = matches!(
            early_camera.as_ref().map(|e| &e.state),
            Some(EarlyCameraState::Opening { .. })
        );
        let has_early_camera_ready = matches!(
            early_camera.as_ref().map(|e| &e.state),
            Some(EarlyCameraState::Ready(_))
        );
        let prewarm_deadline = prewarm
            .as_ref()
            .and_then(|w| w.deadline)
            .into_iter()
            .chain(early_camera.as_ref().and_then(|e| e.deadline))
            .min();
        let should_tick_media = active_media
            .as_ref()
            .is_some_and(|state| !state.local_media_stopped)
            || (active_media.is_none() && has_early_camera_ready);

        tokio::select! {
            _ = cancel.cancelled() => {
                break None;
            }
            req = requests.recv() => {
                let Some(req) = req else {
                    break None;
                };
                match req {
                    ActorRequest::Command {
                        command,
                        early_open,
                        reply,
                    } => {
                        let req_id = command.request_id().to_owned();
                        pending.retain(|_, cmd| !cmd.reply.is_closed());
                        if reply.is_closed() {
                            continue;
                        }
                        if pending.len() >= 64 || pending.contains_key(&req_id) {
                            let code = if pending.contains_key(&req_id) {
                                "duplicate_request"
                            } else {
                                "too_many_pending_commands"
                            };
                            let _ = reply.send(Err(code.into()));
                            continue;
                        }

                        // Stop speculative pre-connect warmers for the call being ended, but keep
                        // `owner_tokens` and any in-flight attach intact until the server confirms
                        // via `CallEvent::State` (a `Cancel` can be rejected as `Stale` if the peer
                        // answered concurrently, in which case the connected call still needs its
                        // owner token to attach media).
                        let ending_call = match &command {
                            CallCommand::Cancel { call_id, .. }
                            | CallCommand::Hangup { call_id, .. }
                            | CallCommand::Reject { call_id, .. } => Some(call_id.as_str()),
                            _ => None,
                        };
                        if let Some(call_id) = ending_call {
                            if prewarm
                                .as_ref()
                                .is_some_and(|w| w.call_id.as_deref() == Some(call_id))
                            {
                                PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                            }
                            if early_camera
                                .as_ref()
                                .is_some_and(|e| e.call_id.as_deref() == Some(call_id))
                            {
                                camera.retire_early(early_camera.take());
                            }
                        }

                        let target_call_id = match &command {
                            CallCommand::Answer { call_id, .. } => Some(call_id.clone()),
                            _ => None,
                        };
                        let can_acquire_media = early_open.is_some();

                        if let Some(spec) = early_open.filter(|_| active_media.is_none() && attaching.is_none()) {
                            if spec.prewarm_audio {
                                let opts = audio_options(&spec.devices);
                                let keep_existing = prewarm
                                    .as_ref()
                                    .is_some_and(|w| w.opts == opts && w.call_id == target_call_id);
                                if keep_existing {
                                    if let Some(w) = prewarm.as_mut() {
                                        w.request_id = req_id.clone();
                                        w.deadline = Some(tokio::time::Instant::now() + PREWARM_DEADLINE);
                                    }
                                } else {
                                    PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                                    prewarm = Some(PrewarmAudio::start(
                                        req_id.clone(),
                                        target_call_id.clone(),
                                        opts,
                                        Some(tokio::time::Instant::now() + PREWARM_DEADLINE),
                                        &mut audio_tasks,
                                    ));
                                }
                            } else {
                                PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                            }

                            if spec.early_camera {
                                let keep_existing = early_camera.as_ref().is_some_and(|e| {
                                    e.camera_device_id == spec.devices.camera_device_id
                                        && e.call_id == target_call_id
                                });
                                if keep_existing {
                                    if let Some(e) = early_camera.as_mut() {
                                        e.request_id = Some(req_id.clone());
                                        e.deadline = Some(tokio::time::Instant::now() + PREWARM_DEADLINE);
                                    }
                                } else {
                                    camera.retire_early(early_camera.take());
                                    early_camera = Some(camera.start_early(
                                        Some(req_id.clone()),
                                        target_call_id.clone(),
                                        spec.devices.camera_device_id.clone(),
                                        Some(tokio::time::Instant::now() + PREWARM_DEADLINE),
                                        ffmpeg.clone(),
                                    ));
                                }
                            } else {
                                camera.retire_early(early_camera.take());
                            }
                        }

                        if let Err(error) = send_json(&mut control.socket, &command).await {
                            if prewarm.as_ref().is_some_and(|w| w.request_id == req_id) {
                                PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                            }
                            if early_camera
                                .as_ref()
                                .is_some_and(|e| e.request_id.as_deref() == Some(req_id.as_str()))
                            {
                                camera.retire_early(early_camera.take());
                            }
                            let _ = reply.send(Err(error.to_string()));
                            break Some("closed".to_string());
                        }
                        pending.insert(
                            req_id,
                            PendingCommand {
                                reply,
                                can_acquire_media,
                                target_call_id,
                            },
                        );
                    }
                    ActorRequest::AttachMedia(request) => {
                        let call_id = request.call_id.clone();
                        if active_media.as_ref().is_some_and(|m| m.call_id == call_id) {
                            let _ = request.reply.send(Ok(()));
                            continue;
                        }
                        if let Some(task) = attaching
                            .as_mut()
                            .filter(|task| task.request.call_id == call_id)
                        {
                            task.additional_replies.push(request.reply);
                            continue;
                        }
                        cancel_attach(&mut attaching, &mut audio_tasks, Err("superseded".into()));
                        audio_tasks.cancel_switch("superseded");
                        camera.stop(active_media.as_mut());
                        if let Some(old) = active_media.take() {
                            old.close(&mut audio_tasks);
                        }
                        let Some(owner_token) = owner_tokens.get(&call_id).cloned() else {
                            let _ = channel.send(DesktopCallPacket::MediaError {
                                code: "media_attach_failed".into(),
                                message: Some("missing_owner_token".into()),
                            });
                            let _ = request.reply.send(Err("missing_owner_token".into()));
                            continue;
                        };
                        let audio_format = match AudioFormat::new(
                            control.format.sample_rate,
                            control.format.channels,
                            control.format.frame_ms,
                        ) {
                            Ok(fmt) => fmt,
                            Err(error) => {
                                let _ = channel.send(DesktopCallPacket::MediaError {
                                    code: "unsupported".into(),
                                    message: Some(error.to_string()),
                                });
                                let _ = request.reply.send(Err("unsupported".into()));
                                continue;
                            }
                        };
                        let audio_opts = audio_options(&request.devices);
                        let warm = PrewarmAudio::take_matching(
                            &mut prewarm,
                            &call_id,
                            &audio_opts,
                            &mut audio_tasks,
                        );
                        let prev_audio_retiring = audio_tasks.retiring.take();
                        let AttachAudioStartup {
                            cancel: audio_cancel,
                            handle: audio_handle,
                            result: audio_result,
                        } = spawn_attach_audio(warm, prev_audio_retiring, audio_opts);
                        let client_id = control.client_id.clone();
                        let control_format = control.format;
                        let endpoint_clone = endpoint.clone();
                        let attach_call_id = call_id.clone();
                        let media_handle = AbortOnDropHandle::new(tokio::spawn(async move {
                            MediaClient::attach_passthrough_parts(
                                &endpoint_clone,
                                &client_id,
                                control_format,
                                &attach_call_id,
                                &owner_token,
                            )
                            .await
                        }));
                        attaching = Some(PendingAttachTask {
                            request,
                            audio_format,
                            media_handle: Some(media_handle),
                            media_result: None,
                            audio_cancel,
                            audio_handle,
                            audio_result,
                            switch: None,
                            additional_replies: Vec::new(),
                            pending_track_events: VecDeque::new(),
                        });
                    }
                    ActorRequest::SetLocalMute { muted } => {
                        if let Some(state) = active_media.as_mut() {
                            state.muted = muted;
                            if muted {
                                state.mic_level.reset();
                            }
                        } else if let Some(task) = attaching.as_mut() {
                            task.request.initial_muted = muted;
                        }
                    }
                    ActorRequest::SetSpeakerMuted { muted } => {
                        if let Some(state) = active_media.as_mut() {
                            state.speaker_muted = muted;
                            if muted {
                                state.speaker_level.reset();
                                if let Some(audio) = state.local_audio.as_mut() {
                                    if let Ok(token) = audio.playback.clear() {
                                        audio.playback_token = token;
                                    }
                                }
                            }
                        } else if let Some(task) = attaching.as_mut() {
                            task.request.speaker_muted = muted;
                        }
                    }
                    ActorRequest::SetLocalCamera { enabled, reply } => {
                        if let Some(state) = active_media.as_mut() {
                            state.camera_enabled = enabled && state.call_type == CallType::Video;
                            if !state.camera_enabled {
                                camera.retire_early(early_camera.take());
                                camera.stop(Some(state));
                                let _ = reply.send(Ok(()));
                            } else {
                                camera.adopt_early_or_start(
                                    state,
                                    &mut early_camera,
                                    ffmpeg.clone(),
                                    Some(reply),
                                );
                            }
                        } else if let Some(task) = attaching.as_mut() {
                            task.request.initial_camera_enabled =
                                enabled && task.request.call_type == CallType::Video;
                            if !task.request.initial_camera_enabled {
                                camera.retire_early(early_camera.take());
                            }
                            let _ = reply.send(Ok(()));
                        } else {
                            let _ = reply.send(Ok(()));
                        }
                    }
                    ActorRequest::SetEarlyCamera {
                        call_id,
                        enabled,
                        devices,
                        reply,
                    } => {
                        if active_media.as_ref().is_some_and(|s| s.call_id == call_id) {
                            let _ = reply.send(Ok(()));
                            continue;
                        }
                        if let Some(task) = attaching
                            .as_mut()
                            .filter(|t| t.request.call_id == call_id)
                        {
                            task.request.initial_camera_enabled =
                                enabled && task.request.call_type == CallType::Video;
                        }
                        if !enabled {
                            if early_camera
                                .as_ref()
                                .is_some_and(|e| e.call_id.as_deref().is_none_or(|id| id == call_id))
                            {
                                camera.retire_early(early_camera.take());
                            }
                            let _ = reply.send(Ok(()));
                        } else {
                            // Refuse stale enable requests once the call has ended, lost ownership,
                            // or another call owns active media so the webcam can never leak open.
                            let call_is_preconnected_video = active_media.is_none()
                                && attaching.as_ref().is_none_or(|t| {
                                    t.request.call_id == call_id
                                        && t.request.call_type == CallType::Video
                                })
                                && control.call.as_ref().is_some_and(|c| {
                                    c.call_id == call_id
                                        && c.owned_by_this_client
                                        && c.call_type == CallType::Video
                                        && matches!(
                                            c.state,
                                            CallState::Dialing
                                                | CallState::Ringing
                                                | CallState::Connecting
                                        )
                                });
                            if !call_is_preconnected_video {
                                let _ = reply.send(Ok(()));
                                continue;
                            }
                            let already_matching = early_camera.as_ref().is_some_and(|e| {
                                e.call_id.as_deref() == Some(call_id.as_str())
                                    && e.camera_device_id == devices.camera_device_id
                            });
                            if !already_matching {
                                camera.retire_early(early_camera.take());
                                early_camera = Some(camera.start_early(
                                    None,
                                    Some(call_id),
                                    devices.camera_device_id,
                                    None,
                                    ffmpeg.clone(),
                                ));
                            }
                            let _ = reply.send(Ok(()));
                        }
                    }
                    ActorRequest::SwitchDevices { selection, reply } => {
                        if let Some(state) = active_media.as_mut() {
                            if state.devices.camera_device_id != selection.camera_device_id {
                                camera.retire_early(early_camera.take());
                            }
                            switch_media_devices(
                                state,
                                selection,
                                reply,
                                &mut audio_tasks,
                                &mut camera,
                                ffmpeg.clone(),
                            );
                        } else if let Some(task) = attaching.as_mut() {
                            if let Some((_, old_reply)) =
                                task.switch.replace((selection, reply))
                            {
                                let _ = old_reply.send(Err("superseded".into()));
                            }
                        } else {
                            // Update early camera / audio pre-warm if user switches devices while ringing.
                            if let Some(early) = early_camera.as_ref() {
                                if early.camera_device_id != selection.camera_device_id {
                                    let req_id = early.request_id.clone();
                                    let cid = early.call_id.clone();
                                    let deadline = early.deadline;
                                    camera.retire_early(early_camera.take());
                                    early_camera = Some(camera.start_early(
                                        req_id,
                                        cid,
                                        selection.camera_device_id.clone(),
                                        deadline,
                                        ffmpeg.clone(),
                                    ));
                                }
                            }
                            if let Some(warm) = prewarm.as_ref() {
                                let opts = audio_options(&selection);
                                if warm.opts != opts {
                                    let req_id = warm.request_id.clone();
                                    let cid = warm.call_id.clone();
                                    let deadline = warm.deadline;
                                    PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                                    prewarm = Some(PrewarmAudio::start(
                                        req_id,
                                        cid,
                                        opts,
                                        deadline,
                                        &mut audio_tasks,
                                    ));
                                }
                            }
                            let _ = reply.send(Ok(()));
                        }
                    }
                    ActorRequest::StopLocalMedia { call_id } => {
                        let scope_matches = |cid: Option<&str>| {
                            call_id.is_none() || call_id.as_deref() == cid
                        };
                        if let Some(cid) = call_id.as_deref() {
                            if prewarm.as_ref().is_some_and(|w| w.call_id.as_deref() == Some(cid)) {
                                PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                            }
                            if early_camera.as_ref().is_some_and(|e| e.call_id.as_deref() == Some(cid)) {
                                camera.retire_early(early_camera.take());
                            }
                            if attaching.as_ref().is_some_and(|t| t.request.call_id == cid) {
                                cancel_attach(&mut attaching, &mut audio_tasks, Ok(()));
                            }
                        } else {
                            PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                            camera.retire_early(early_camera.take());
                            cancel_attach(&mut attaching, &mut audio_tasks, Ok(()));
                        }
                        if active_media
                            .as_ref()
                            .is_some_and(|s| scope_matches(Some(s.call_id.as_str())))
                        {
                            audio_tasks.cancel_switch("closed");
                            camera.stop(active_media.as_mut());
                            if let Some(state) = active_media.as_mut() {
                                state.stop_local_audio(&mut audio_tasks);
                            }
                        }
                    }
                    ActorRequest::StopMedia { call_id } => {
                        if let Some(cid) = call_id.as_deref() {
                            if prewarm.as_ref().is_some_and(|w| w.call_id.as_deref() == Some(cid)) {
                                PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                            }
                            if early_camera.as_ref().is_some_and(|e| e.call_id.as_deref() == Some(cid)) {
                                camera.retire_early(early_camera.take());
                            }
                            if attaching.as_ref().is_some_and(|t| t.request.call_id == cid) {
                                cancel_attach(&mut attaching, &mut audio_tasks, Ok(()));
                            }
                            owner_tokens.remove(cid);
                            for waiter in pending.values_mut() {
                                if waiter.target_call_id.as_deref() == Some(cid) {
                                    waiter.can_acquire_media = false;
                                }
                            }
                            if active_media.as_ref().is_some_and(|s| s.call_id == cid) {
                                audio_tasks.cancel_switch("closed");
                                camera.stop(active_media.as_mut());
                                if let Some(old) = active_media.take() {
                                    old.close(&mut audio_tasks);
                                }
                            }
                        } else {
                            PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                            camera.retire_early(early_camera.take());
                            cancel_attach(&mut attaching, &mut audio_tasks, Ok(()));
                            audio_tasks.cancel_switch("closed");
                            owner_tokens.clear();
                            for waiter in pending.values_mut() {
                                waiter.can_acquire_media = false;
                            }
                            camera.stop(active_media.as_mut());
                            if let Some(old) = active_media.take() {
                                old.close(&mut audio_tasks);
                            }
                        }
                    }
                    ActorRequest::VideoFrameAck => {
                        if let Some(state) = active_media.as_mut() {
                            state.video_in_flight_since = None;
                            state.flush_video_frames(&channel, video_channel.as_ref());
                        } else if let Some(early) = early_camera.as_mut() {
                            early.video_in_flight_since = None;
                            early.flush_self_view(
                                video_visibility.is_visible(),
                                &channel,
                                video_channel.as_ref(),
                            );
                        }
                    }
                    ActorRequest::SetVideoVisible { visible, seq } => {
                        let Some(became_visible) = video_visibility.apply(visible, seq) else {
                            continue;
                        };
                        if let Some(state) = active_media.as_mut() {
                            state.video_visible = visible;
                            if became_visible {
                                state.video_in_flight_since = None;
                                state.flush_video_frames(&channel, video_channel.as_ref());
                            }
                        } else if let Some(early) = early_camera.as_mut() {
                            if became_visible {
                                early.video_in_flight_since = None;
                                early.flush_self_view(
                                    video_visibility.is_visible(),
                                    &channel,
                                    video_channel.as_ref(),
                                );
                            }
                        }
                    }
                }
            }
            event = control.next_event() => {
                match event {
                    Ok(event) => {
                        control.update(&event);
                        if let CallEvent::CommandResult {
                            request_id,
                            status,
                            call_id,
                            owner_token,
                            code,
                        } = &event
                        {
                            let waiter = pending.remove(request_id);
                            let accepted = matches!(
                                status,
                                CallCommandStatus::Accepted | CallCommandStatus::Replayed
                            );
                            let can_acquire_media = waiter.as_ref().is_some_and(|w| {
                                w.can_acquire_media && !w.reply.is_closed()
                            });
                            if accepted && can_acquire_media {
                                if let (Some(cid), Some(token)) =
                                    (call_id.as_ref(), owner_token.as_ref())
                                {
                                    owner_tokens.insert(cid.clone(), token.clone());
                                }
                            }
                            if let Some(warm) =
                                prewarm.as_mut().filter(|w| w.request_id == *request_id)
                            {
                                if accepted
                                    && can_acquire_media
                                    && call_id.is_some()
                                    && owner_token.is_some()
                                {
                                    warm.call_id.clone_from(call_id);
                                    warm.deadline = None;
                                } else {
                                    PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                                }
                            }
                            if let Some(early) = early_camera
                                .as_mut()
                                .filter(|e| e.request_id.as_deref() == Some(request_id.as_str()))
                            {
                                if accepted
                                    && can_acquire_media
                                    && call_id.is_some()
                                    && owner_token.is_some()
                                {
                                    early.call_id.clone_from(call_id);
                                    early.deadline = None;
                                } else {
                                    camera.retire_early(early_camera.take());
                                }
                            }
                            if let Some(PendingCommand { reply, .. }) = waiter {
                                if !accepted {
                                    let err_code = serde_json::to_value(code)
                                        .ok()
                                        .and_then(|v| v.as_str().map(str::to_owned))
                                        .unwrap_or_else(|| "request_failed".into());
                                    let _ = reply.send(Err(err_code));
                                } else {
                                    let _ = reply.send(Ok(OwnerResult {
                                        call_id: call_id.clone(),
                                        owner_token: owner_token.clone(),
                                    }));
                                }
                            }
                        }
                        // Enforce hardware and media teardown directly in Rust, scoped to call_id
                        // so a stale event for an older call never kills a newer call's pre-warm.
                        match &event {
                            CallEvent::State { call }
                                if !call.owned_by_this_client
                                    || matches!(
                                        call.state,
                                        CallState::Ending | CallState::Ended | CallState::Uncertain
                                    ) =>
                            {
                                if prewarm
                                    .as_ref()
                                    .is_some_and(|w| w.call_id.as_deref() == Some(call.call_id.as_str()))
                                {
                                    PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                                }
                                if early_camera
                                    .as_ref()
                                    .is_some_and(|e| e.call_id.as_deref() == Some(call.call_id.as_str()))
                                {
                                    camera.retire_early(early_camera.take());
                                }
                                if !call.owned_by_this_client || call.state != CallState::Ending {
                                    owner_tokens.remove(&call.call_id);
                                }
                                if attaching
                                    .as_ref()
                                    .is_some_and(|task| task.request.call_id == call.call_id)
                                {
                                    cancel_attach(&mut attaching, &mut audio_tasks, Ok(()));
                                }
                                if active_media
                                    .as_ref()
                                    .is_some_and(|m| m.call_id == call.call_id)
                                {
                                    audio_tasks.cancel_switch("closed");
                                    camera.stop(active_media.as_mut());
                                    if let Some(state) = active_media.as_mut() {
                                        state.stop_local_audio(&mut audio_tasks);
                                    }
                                    if !call.owned_by_this_client || call.state != CallState::Ending
                                    {
                                        if let Some(old) = active_media.take() {
                                            old.close(&mut audio_tasks);
                                        }
                                    }
                                }
                            }
                            CallEvent::Availability { availability }
                                if !availability.busy || !availability.owned_by_this_client =>
                            {
                                PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                                camera.retire_early(early_camera.take());
                                owner_tokens.clear();
                                cancel_attach(&mut attaching, &mut audio_tasks, Ok(()));
                                audio_tasks.cancel_switch("closed");
                                camera.stop(active_media.as_mut());
                                if let Some(old) = active_media.take() {
                                    old.close(&mut audio_tasks);
                                }
                            }
                            _ => {}
                        }
                        if let Some(state) = active_media.as_mut() {
                            let call_id = state.call_id.clone();
                            if let Some(track_id) = apply_receive_event(
                                &mut state.media.receive,
                                &mut state.media.receive_video,
                                &call_id,
                                &event,
                                &channel,
                            ) {
                                state.track_levels.remove(&track_id);
                            }
                            if let CallEvent::State { call } = &event {
                                if call.call_id == call_id {
                                    let _ = state.media.receive.roster(call);
                                    state.media.receive_video.roster(call);
                                }
                            }
                            if let Ok((_, video_send_changed)) =
                                state.media.synchronize_tracks(&control, &call_id)
                            {
                                if video_send_changed {
                                    camera.adopt_early_or_start(
                                        state,
                                        &mut early_camera,
                                        ffmpeg.clone(),
                                        None,
                                    );
                                }
                            }
                        } else if let Some(task) = attaching.as_mut() {
                            task.buffer_track_event(&event);
                        }
                        if let Ok(value) = sanitized_event_value(&event) {
                            if channel.send(DesktopCallPacket::Event { event: value }).is_err() {
                                break None;
                            }
                        }
                    }
                    Err(error) => {
                        debug_call(
                            "desktop-control",
                            format_args!("control socket closed: {error:#}"),
                        );
                        break Some("closed".to_string());
                    }
                }
            }
            media_msg = async {
                match active_media.as_mut() {
                    Some(state) => state.media.next_message().await,
                    None => std::future::pending().await,
                }
            }, if has_media => {
                match media_msg {
                    Ok(Message::Binary(bytes)) => {
                        if let Some(state) = active_media.as_mut() {
                            match WireMediaFrame::decode(&bytes) {
                                Ok(wire) => match wire.kind {
                                    MediaPayloadKind::PcmS16le => {
                                        let elapsed = state.media.attached_elapsed();
                                        let track_levels = &mut state.track_levels;
                                        let _ = state.media.receive.wire_frame(
                                            &wire,
                                            elapsed,
                                            |track_id, _, samples| {
                                                track_levels
                                                    .entry(track_id)
                                                    .or_default()
                                                    .observe_i16(samples);
                                            },
                                        );
                                    }
                                    MediaPayloadKind::Jpeg => {
                                        if state.media.receive_video.binary_frame(&wire) {
                                            state.flush_video_frames(
                                                &channel,
                                                video_channel.as_ref(),
                                            );
                                        }
                                    }
                                    MediaPayloadKind::H265AnnexB | MediaPayloadKind::H264AnnexB => {
                                    }
                                },
                                Err(error) => {
                                    debug_call(
                                        "desktop-media",
                                        format_args!("dropped malformed media frame: {error:#}"),
                                    );
                                }
                            }
                        }
                    }
                    Ok(Message::Text(text)) => {
                        if let Ok(Some(event)) =
                            wechat_call_client::transport::parse_call_event_str(&text)
                        {
                            match event {
                                CallEvent::VideoKeyframeRequested { .. } => {
                                    if camera.keyframe.is_none() && camera.starting.is_none() {
                                        if let Some(state) = active_media.as_mut().filter(|s| {
                                            !s.local_media_stopped && s.camera_enabled
                                        }) {
                                            if state
                                                .local_video
                                                .as_mut()
                                                .is_some_and(LocalCameraCapture::has_exited)
                                            {
                                                if let Some(mut capture) = state.local_video.take()
                                                {
                                                    let target_call_id = state.call_id.clone();
                                                    let target_video_gen = state.video_gen;
                                                    let handle =
                                                        tokio::task::spawn_blocking(move || {
                                                            let result = capture.request_keyframe();
                                                            (capture, result)
                                                        });
                                                    camera.keyframe = Some(PendingKeyframeTask {
                                                        call_id: target_call_id,
                                                        video_gen: target_video_gen,
                                                        handle,
                                                    });
                                                }
                                            }
                                        }
                                    }
                                }
                                CallEvent::Error { code } => {
                                    let code = serde_json::to_value(code)
                                        .ok()
                                        .and_then(|v| v.as_str().map(str::to_owned))
                                        .unwrap_or_else(|| "media_error".into());
                                    let _ = channel.send(DesktopCallPacket::MediaError {
                                        code,
                                        message: None,
                                    });
                                }
                                _ => {}
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        debug_call(
                            "desktop-media",
                            format_args!("media socket closed: {error:#}"),
                        );
                        audio_tasks.cancel_switch("closed");
                        camera.stop(active_media.as_mut());
                        if let Some(old) = active_media.take() {
                            old.close(&mut audio_tasks);
                        }
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "media_closed".into(),
                            message: Some(error.to_string()),
                        });
                    }
                }
            }
            _ = audio_tick.tick(), if should_tick_media => {
                if let Some(state) = active_media.as_mut() {
                    let mut media_write_failed: Option<String> = None;
                    let frame_samples = state.audio_format.samples_per_frame();
                    if let Some(audio) = state.local_audio.as_mut() {
                        match audio.frame(frame_samples, state.muted) {
                            Ok(samples) => {
                                if !state.muted {
                                    state.mic_level.observe_i16(&samples);
                                }
                                if let Err(error) =
                                    state.media.send_pcm(&samples, state.audio_format).await
                                {
                                    debug_call(
                                        "desktop-media",
                                        format_args!("pcm send failed: {error:#}"),
                                    );
                                    media_write_failed = Some(error.to_string());
                                }
                            }
                            Err(error) => {
                                let _ = channel.send(DesktopCallPacket::MediaError {
                                    code: "microphone_unavailable".into(),
                                    message: Some(error.to_string()),
                                });
                                audio_tasks.retire_audio(state.local_audio.take());
                            }
                        }
                    }

                    if media_write_failed.is_none() {
                        // Advance receive mixer monotonically even when local audio is absent.
                        let elapsed = state.media.attached_elapsed();
                        if let Ok(frames) = state.media.receive.render_due(elapsed) {
                            for frame in frames {
                                if state.speaker_muted {
                                    continue;
                                }
                                state.speaker_level.observe_i16(&frame);
                                if let Some(audio) = &state.local_audio {
                                    let floats: Vec<f32> = frame
                                        .iter()
                                        .map(|&sample| f32::from(sample) / 32768.0)
                                        .collect();
                                    let _ = audio.playback.enqueue(
                                        audio.playback_token,
                                        &floats,
                                        state.audio_format.sample_rate(),
                                    );
                                }
                            }
                        }

                        // Pump outgoing video frames (capped per tick so audio never starves).
                        for _ in 0..4 {
                            let next_frame = state
                                .local_video
                                .as_mut()
                                .and_then(LocalCameraCapture::try_recv_encoded);
                            let Some(frame) = next_frame else {
                                break;
                            };
                            if let Err(error) = state.media.send_video(&frame).await {
                                debug_call(
                                    "desktop-media",
                                    format_args!("video send failed: {error:#}"),
                                );
                                media_write_failed = Some(error.to_string());
                                break;
                            }
                        }
                        if media_write_failed.is_none() {
                            let local_jpeg = state
                                .local_video
                                .as_ref()
                                .and_then(LocalCameraCapture::try_recv_self_view)
                                .or_else(|| {
                                    early_camera
                                        .as_ref()
                                        .filter(|e| {
                                            e.call_id
                                                .as_deref()
                                                .is_none_or(|id| id == state.call_id)
                                        })
                                        .and_then(EarlyCamera::try_recv_self_view)
                                });
                            if let Some(jpeg) = local_jpeg {
                                state.pending_local_jpeg = Some(jpeg);
                            }
                            state.flush_video_frames(&channel, video_channel.as_ref());
                        }
                    }
                    if let Some(message) = media_write_failed {
                        audio_tasks.cancel_switch("closed");
                        camera.retire_early(early_camera.take());
                        camera.stop(active_media.as_mut());
                        if let Some(old) = active_media.take() {
                            old.close(&mut audio_tasks);
                        }
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "media_closed".into(),
                            message: Some(message),
                        });
                    }
                } else if let Some(early) = early_camera.as_mut() {
                    early.flush_self_view(
                        video_visibility.is_visible(),
                        &channel,
                        video_channel.as_ref(),
                    );
                }
            }
            Ok(()) = sounding_rx.changed() => {
                let next = sounding_rx.borrow_and_update().get(&endpoint.account).cloned();
                if next != last_sounding_call_id {
                    last_sounding_call_id = next.clone();
                    let _ = channel.send(DesktopCallPacket::OsCallAlert { call_id: next });
                }
            }
            _ = async {
                if let Some(deadline) = prewarm_deadline {
                    tokio::time::sleep_until(deadline).await;
                }
            }, if prewarm_deadline.is_some() => {
                let now = tokio::time::Instant::now();
                if prewarm
                    .as_ref()
                    .and_then(|w| w.deadline)
                    .is_some_and(|d| d <= now)
                {
                    PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
                }
                if early_camera
                    .as_ref()
                    .and_then(|e| e.deadline)
                    .is_some_and(|d| d <= now)
                {
                    camera.retire_early(early_camera.take());
                }
            }
            opened = async {
                match prewarm.as_mut().map(|w| &mut w.audio) {
                    Some(WarmAudio::Opening { handle, .. }) => handle.await,
                    _ => std::future::pending().await,
                }
            }, if has_prewarm_opening => {
                match opened {
                    Ok(Ok(audio)) if active_media.is_none() => {
                        if let Some(warm) = prewarm.as_mut() {
                            warm.audio = WarmAudio::Ready(audio);
                        }
                    }
                    Ok(Ok(audio)) => {
                        audio_tasks.retire_audio(Some(audio));
                        prewarm = None;
                    }
                    _ => {
                        // Attach retries cold if pre-warm could not acquire a device.
                        prewarm = None;
                    }
                }
            }
            early_res = async {
                match early_camera.as_mut().map(|e| &mut e.state) {
                    Some(EarlyCameraState::Opening { handle, .. }) => handle.await,
                    _ => std::future::pending().await,
                }
            }, if has_early_camera_opening => {
                match early_res {
                    Ok(Ok(capture)) if active_media.is_none() => {
                        if let Some(early) = early_camera.as_mut() {
                            early.state = EarlyCameraState::Ready(Box::new(capture));
                        }
                    }
                    Ok(Ok(capture)) => {
                        camera.retire_capture(Some(capture));
                        early_camera = None;
                    }
                    Ok(Err(error)) => {
                        early_camera = None;
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "camera_unavailable".into(),
                            message: Some(error.to_string()),
                        });
                    }
                    Err(_) => {
                        early_camera = None;
                    }
                }
            }
            step = async {
                match attaching.as_mut() {
                    Some(task) => task.next_step().await,
                    None => std::future::pending().await,
                }
            }, if has_attach => {
                if let Some(task) = attaching.as_mut() {
                    match step {
                        AttachStep::Media(res) => task.media_result = Some(*res),
                        AttachStep::Audio(res) => task.audio_result = Some(res),
                    }
                    if task.has_pending_work() {
                        continue;
                    }
                }
                let Some(mut task) = attaching.take() else {
                    continue;
                };
                let media_res = task
                    .media_result
                    .take()
                    .unwrap_or_else(|| Err(anyhow::anyhow!("media attach missing")));
                let audio_res = task
                    .audio_result
                    .take()
                    .unwrap_or_else(|| Err(anyhow::anyhow!("audio attach missing")));
                let AttachMediaRequest {
                    call_id,
                    call_type,
                    initial_muted,
                    initial_camera_enabled,
                    devices,
                    speaker_muted,
                    reply,
                } = *task.request;
                if reply.is_closed() && task.additional_replies.iter().all(|r| r.is_closed()) {
                    if early_camera
                        .as_ref()
                        .is_some_and(|e| e.call_id.as_deref() == Some(call_id.as_str()))
                    {
                        camera.retire_early(early_camera.take());
                    }
                    if let Ok(mut media) = media_res {
                        tokio::spawn(async move {
                            let _ = timeout(Duration::from_secs(2), media.socket.close(None)).await;
                        });
                    }
                    if let Ok(audio) = audio_res {
                        audio_tasks.retire_audio(Some(audio));
                    }
                    continue;
                }
                let replies = std::iter::once(reply).chain(task.additional_replies);
                let mut media = match media_res {
                    Ok(media) => media,
                    Err(error) => {
                        if early_camera
                            .as_ref()
                            .is_some_and(|e| e.call_id.as_deref() == Some(call_id.as_str()))
                        {
                            camera.retire_early(early_camera.take());
                        }
                        if let Ok(audio) = audio_res {
                            audio_tasks.retire_audio(Some(audio));
                        }
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "media_attach_failed".into(),
                            message: Some(error.to_string()),
                        });
                        for r in replies {
                            let _ = r.send(Err("media_attach_failed".into()));
                        }
                        if let Some((_, switch_reply)) = task.switch {
                            let _ = switch_reply.send(Err("media_attach_failed".into()));
                        }
                        continue;
                    }
                };
                let local_audio = audio_res;
                let _ = media.synchronize_tracks(&control, &call_id);
                replay_pending_track_events(
                    task.pending_track_events,
                    &mut media.receive,
                    &mut media.receive_video,
                    &call_id,
                    &channel,
                );
                if let Some(call) = control.call.as_ref().filter(|c| c.call_id == call_id) {
                    let _ = media.receive.roster(call);
                    media.receive_video.roster(call);
                }
                let _ = channel.send(DesktopCallPacket::TracksSynced {
                    tracks: all_media_tracks(&media),
                });
                let local_audio = match local_audio {
                    Ok(mut audio) => {
                        // Do not transmit samples captured during signaling or attachment.
                        audio.discard_capture();
                        Some(audio)
                    }
                    Err(error) => {
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "microphone_unavailable".into(),
                            message: Some(error.to_string()),
                        });
                        None
                    }
                };
                let state = active_media.insert(ActiveMediaState {
                    call_id,
                    call_type,
                    media,
                    audio_format: task.audio_format,
                    local_audio,
                    local_video: None,
                    video_gen: 0,
                    active_camera_id: None,
                    active_video_format: None,
                    devices,
                    muted: initial_muted,
                    camera_enabled: initial_camera_enabled && call_type == CallType::Video,
                    speaker_muted,
                    local_media_stopped: false,
                    mic_level: SignalLevel::default(),
                    speaker_level: SignalLevel::default(),
                    track_levels: BTreeMap::new(),
                    last_sent_levels: None,
                    last_local_jpeg: None,
                    pending_local_jpeg: None,
                    video_visible: video_visibility.is_visible(),
                    video_in_flight_since: None,
                });
                for r in replies {
                    let _ = r.send(Ok(()));
                }
                if let Some((selection, switch_reply)) = task.switch {
                    let camera_changed = state.devices.camera_device_id != selection.camera_device_id;
                    if camera_changed {
                        camera.retire_early(early_camera.take());
                    }
                    switch_media_devices(
                        state,
                        selection,
                        switch_reply,
                        &mut audio_tasks,
                        &mut camera,
                        ffmpeg.clone(),
                    );
                    // If the mid-attach switch only changed audio devices, still adopt/start video.
                    if !camera_changed {
                        camera.adopt_early_or_start(
                            state,
                            &mut early_camera,
                            ffmpeg.clone(),
                            None,
                        );
                    }
                } else {
                    // Seamlessly hand off ringing Stage 1 camera into connected Stage 2 without reopening.
                    camera.adopt_early_or_start(state, &mut early_camera, ffmpeg.clone(), None);
                }
            }
            result = async {
                match audio_tasks.switching.as_mut() {
                    Some(task) => (&mut task.handle).await,
                    None => std::future::pending().await,
                }
            }, if has_audio_switch => {
                let Some(task) = audio_tasks.switching.take() else {
                    continue;
                };
                let outcome = match result
                    .context("audio switch task failed")
                    .and_then(|res| res)
                {
                    Ok(mut audio) => {
                        if let Some(state) =
                            active_media.as_mut().filter(|s| !s.local_media_stopped)
                        {
                            audio.discard_capture();
                            let prev = state.local_audio.replace(audio);
                            audio_tasks.retire_audio(prev);
                        } else {
                            audio_tasks.retire_audio(Some(audio));
                        }
                        Ok(())
                    }
                    Err(error) => {
                        if let Some(state) = active_media.as_mut() {
                            // Clear stored audio selection on failure so retrying the same device works.
                            let old = state.local_audio.as_ref().map(|a| &a.options);
                            state.devices.input_device_id =
                                old.and_then(|o| o.input_device.clone());
                            state.devices.output_device_id =
                                old.and_then(|o| o.output_device.clone());
                        }
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "microphone_unavailable".into(),
                            message: Some(error.to_string()),
                        });
                        Err("microphone_unavailable".into())
                    }
                };
                let _ = task.reply.send(outcome);
            }
            result = async {
                match camera.starting.as_mut() {
                    Some(task) => (&mut task.handle).await,
                    None => std::future::pending().await,
                }
            }, if has_camera_start => {
                let Some(task) = camera.starting.take() else {
                    continue;
                };
                let outcome = match result
                    .context("camera startup task failed")
                    .and_then(|res| res)
                {
                    Ok(capture) => {
                        if let Some(state) = active_media.as_mut().filter(|s| {
                            s.call_id == task.call_id
                                && s.video_gen == task.video_gen
                                && !s.local_media_stopped
                                && s.camera_enabled
                                && s.video_track_is_active()
                        }) {
                            state.local_video = Some(capture);
                            state.active_camera_id = task.camera_device_id;
                            state.active_video_format = Some(task.format);
                            Ok(())
                        } else {
                            camera.retire_capture(Some(capture));
                            Err("superseded".into())
                        }
                    }
                    Err(error) => {
                        if let Some(state) = active_media.as_mut().filter(|s| {
                            s.call_id == task.call_id && s.video_gen == task.video_gen
                        }) {
                            state.active_camera_id = None;
                            state.active_video_format = None;
                            state.pending_local_jpeg = None;
                        }
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "camera_unavailable".into(),
                            message: Some(error.to_string()),
                        });
                        Err("camera_unavailable".into())
                    }
                };
                for reply in task.replies {
                    let _ = reply.send(outcome.clone());
                }
            }
            keyframe_res = async {
                match camera.keyframe.as_mut() {
                    Some(task) => (&mut task.handle).await,
                    None => std::future::pending().await,
                }
            }, if has_keyframe_task => {
                if let Some(task) = camera.keyframe.take() {
                    if let Ok((capture, result)) = keyframe_res {
                        let still_valid = active_media.as_ref().is_some_and(|state| {
                            state.call_id == task.call_id
                                && state.video_gen == task.video_gen
                                && !state.local_media_stopped
                                && state.camera_enabled
                                && state.video_track_is_active()
                                && state.local_video.is_none()
                        });
                        if still_valid {
                            if let Err(error) = result {
                                debug_call(
                                    "desktop-media",
                                    format_args!("camera keyframe recovery failed: {error:#}"),
                                );
                            }
                            if let Some(state) = active_media.as_mut() {
                                state.local_video = Some(capture);
                            }
                        } else {
                            camera.retire_capture(Some(capture));
                        }
                    }
                }
            }
            _ = level_tick.tick(), if has_media => {
                if let Some(state) = active_media.as_mut() {
                    state.mic_level.advance();
                    state.speaker_level.advance();
                    let mut track_levels = BTreeMap::new();
                    for (&track_id, level) in &mut state.track_levels {
                        level.advance();
                        track_levels.insert(track_id, level.normalized());
                    }
                    let mic_level = state.mic_level.normalized();
                    let speaker_level = state.speaker_level.normalized();
                    let quantized =
                        QuantizedLevels::from_normalized(mic_level, speaker_level, &track_levels);
                    if state.last_sent_levels.as_ref() != Some(&quantized) {
                        state.last_sent_levels = Some(quantized);
                        let _ = channel.send(DesktopCallPacket::Levels {
                            mic_level,
                            speaker_level,
                            track_levels,
                        });
                    }
                }
            }
        }
    };

    PrewarmAudio::stop(prewarm.take(), &mut audio_tasks);
    camera.retire_early(early_camera.take());
    cancel_attach(
        &mut attaching,
        &mut audio_tasks,
        disconnect_code.clone().map_or(Ok(()), Err),
    );
    audio_tasks.cancel_switch("closed");
    camera.stop(active_media.as_mut());
    if let Some(old) = active_media.take() {
        old.close(&mut audio_tasks);
    }
    if let Some(retiring) = camera.retiring.take() {
        let _ = timeout(TEARDOWN_TIMEOUT, retiring).await;
    }
    audio_tasks.wait_retiring().await;
    for (_, waiter) in pending.drain() {
        let _ = waiter.reply.send(Err("closed".into()));
    }
    control.close().await;
    if let Some(code) = disconnect_code {
        let _ = channel.send(DesktopCallPacket::Disconnected { code });
    }
}

// Tauri binds Channel directly as a command argument, but Option<Channel<_>>
// cannot deserialize. Resolve the optional channel ID on the invoking WebView.
#[tauri::command]
pub async fn call_connect(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    channel: Channel<DesktopCallPacket>,
    video_channel: Option<JavaScriptChannelId>,
    video_visible: Option<bool>,
    webview: Webview,
) -> Result<CallConnectResponse, String> {
    let video_channel = video_channel.map(|id| id.channel_on(webview));
    let endpoint = resolve_active_endpoint(&state, &connection_id, &account_id).await?;
    let ffmpeg = resolve_ffmpeg(&state.binaries);
    let session_id = state.calls.next_session.fetch_add(1, Ordering::AcqRel) + 1;

    // Warm the FFmpeg encoder capability cache before opening the control socket so no
    // socket events sit unread during probing.
    let ffmpeg_for_probe = ffmpeg.clone();
    let probed_video_caps = tokio::task::spawn_blocking(move || {
        video::client_video_capabilities(true, ffmpeg_for_probe.as_deref())
    })
    .await
    .ok()
    .flatten();

    let (mut control, hello_event) = ControlClient::connect(&endpoint)
        .await
        .map_err(|error| map_connect_error(&error))?;

    let daemon_supports_video = control.capabilities.direct_video
        || control.capabilities.conference_video
        || control.video_capabilities.is_some();
    let client_video_caps = if daemon_supports_video {
        probed_video_caps
    } else {
        None
    };
    let control_format = control.format;
    let hello_json = sanitized_event_value(&hello_event).map_err(|error| error.to_string())?;
    let sounding_rx = state.notifications.subscribe_sounding_calls();

    let (tx, previous) = {
        let mut accounts = state.calls.accounts.lock().await;
        if accounts
            .get(&account_id)
            .is_some_and(|existing| existing.session_id > session_id)
        {
            drop(accounts);
            control.close().await;
            return Err("closed".into());
        }
        let cancel = state.calls.root_cancel.child_token();
        let (tx, rx) = mpsc::unbounded_channel();
        let actor_cancel = cancel.clone();
        let task = tauri::async_runtime::spawn(run_account_actor(
            endpoint,
            ffmpeg,
            control,
            rx,
            channel,
            video_channel,
            video_visible.unwrap_or(true),
            sounding_rx,
            actor_cancel,
        ));
        let replaced = accounts.insert(
            account_id,
            AccountHandle {
                session_id,
                connection_id,
                cancel,
                tx: tx.clone(),
                task,
            },
        );
        (tx, replaced)
    };
    if let Some(old) = previous {
        old.cancel.cancel();
        let _ = timeout(Duration::from_secs(4), old.task).await;
    }

    // Send `call.ready` through the live actor so interleaved offers/state updates are
    // forwarded to the WebView in order rather than swallowed.
    let ready_cmd = CallCommand::Ready {
        request_id: uuid::Uuid::new_v4().to_string(),
        ready: true,
        format: control_format,
        scope: Some(CallReadyScope::All),
        video: client_video_caps,
    };
    if let Err(error) = send_actor_command(&tx, ready_cmd).await {
        debug_call(
            "desktop-control",
            format_args!("call.ready rejected or failed (staying connected): {error}"),
        );
    }

    Ok(CallConnectResponse {
        session_id,
        hello: hello_json,
    })
}

#[tauri::command]
pub async fn call_disconnect(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    session_id: Option<u64>,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    state
        .calls
        .disconnect_account(&connection_id, &account_id, session_id)
        .await;
    Ok(())
}

#[tauri::command]
pub async fn call_devices(state: State<'_, Desktop>) -> Result<CallDevicesSnapshotDto, String> {
    let ffmpeg = resolve_ffmpeg(&state.binaries);
    tokio::task::spawn_blocking(move || {
        let mut audio_inputs = Vec::new();
        let mut audio_outputs = Vec::new();
        let permission_state = match wechat_audio::AudioSession::devices() {
            Ok(list) => {
                for dev in list {
                    let Some(id) = dev.id.filter(|id| !id.trim().is_empty()) else {
                        continue;
                    };
                    let dto = CallDeviceDto {
                        id,
                        label: dev.name,
                        kind: if dev.input {
                            "audioinput"
                        } else {
                            "audiooutput"
                        },
                        is_default: dev.is_default,
                    };
                    if dev.input {
                        audio_inputs.push(dto);
                    } else {
                        audio_outputs.push(dto);
                    }
                }
                "granted"
            }
            Err(_) => "unknown",
        };
        let video_inputs = video::list_cameras_fresh_with_ffmpeg(ffmpeg.as_deref())
            .into_iter()
            .map(|cam| CallDeviceDto {
                id: cam.id,
                label: cam.name,
                kind: "videoinput",
                is_default: cam.is_default,
            })
            .collect();
        CallDevicesSnapshotDto {
            audio_inputs,
            audio_outputs,
            video_inputs,
            permission_state,
            supports_output_selection: true,
        }
    })
    .await
    .map_err(|_| "Device listing failed".into())
}

#[tauri::command]
pub async fn call_preview_start(
    state: State<'_, Desktop>,
    camera_id: Option<String>,
    channel: Channel<DesktopPreviewPacket>,
    video_channel: Option<JavaScriptChannelId>,
    visible: Option<bool>,
    webview: Webview,
) -> Result<u64, String> {
    let video_channel = video_channel.map(|id| id.channel_on(webview));
    let _ = validate_camera_id_syntax(camera_id.as_deref())?;
    let ffmpeg = resolve_ffmpeg(&state.binaries);
    let gen = state.calls.preview_gen.fetch_add(1, Ordering::AcqRel) + 1;
    state.calls.stop_preview_older_than(gen).await;

    // Register this boot in `preview.retiring` before opening the webcam so any concurrent
    // `call_preview_stop`, `call_preview_start`, or `call_dial` waits for boot/teardown to
    // finish instead of racing on exclusive camera backends (V4L2 / DirectShow).
    let boot_done_tx = {
        let mut guard = state.calls.preview.lock().await;
        if state.calls.preview_gen.load(Ordering::Acquire) != gen {
            return Err("preview_superseded".into());
        }
        let (tx, rx) = watch::channel(false);
        guard.retiring = Some((gen, rx));
        tx
    };
    let finish_boot = |preview_slot: Arc<Mutex<PreviewState>>, tx: watch::Sender<bool>| async move {
        let _ = tx.send(true);
        let mut guard = preview_slot.lock().await;
        if guard.retiring.as_ref().is_some_and(|(id, _)| *id == gen) {
            guard.retiring = None;
        }
    };

    let capture =
        match tokio::task::spawn_blocking(move || -> Result<LocalCameraCapture, String> {
            let source = resolve_verified_camera_source(camera_id.as_deref(), ffmpeg.as_deref())?;
            LocalCameraCapture::start(&source, 640, 480, 15, ffmpeg.as_deref())
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|_| "Camera preview task failed".to_string())
        {
            Ok(Ok(capture)) => capture,
            Ok(Err(err)) => {
                finish_boot(state.calls.preview.clone(), boot_done_tx).await;
                return Err(err);
            }
            Err(err) => {
                finish_boot(state.calls.preview.clone(), boot_done_tx).await;
                return Err(err);
            }
        };

    // If another preview start/stop or call start arrived while FFmpeg was booting,
    // immediately dispose this superseded capture off the Tokio worker thread and
    // return an error so stale callers never tear down the newer preview.
    if state.calls.preview_gen.load(Ordering::Acquire) != gen {
        stop_video_handle(Some(capture)).await;
        finish_boot(state.calls.preview.clone(), boot_done_tx).await;
        return Err("preview_superseded".into());
    }

    let cancel = state.calls.root_cancel.child_token();
    let loop_cancel = cancel.clone();
    let flow = Arc::new(PreviewFlowControl::new(visible.unwrap_or(true)));
    let task_flow = flow.clone();
    let task = tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                _ = loop_cancel.cancelled() => break,
                _ = task_flow.wait_for_slot() => {}
            }
            let bytes = tokio::select! {
                _ = loop_cancel.cancelled() => break,
                frame = capture.recv_latest_self_view() => {
                    let Some(bytes) = frame else { break };
                    bytes
                }
            };
            if !task_flow.try_claim_slot(Instant::now()) {
                continue;
            }
            let send_ok = if let Some(vch) = &video_channel {
                vch.send(InvokeResponseBody::Raw(bytes)).is_ok()
            } else {
                channel
                    .send(DesktopPreviewPacket::Frame {
                        jpeg: STANDARD.encode(&bytes),
                    })
                    .is_ok()
            };
            if !send_ok {
                break;
            }
        }
        stop_video_handle(Some(capture)).await;
        let _ = channel.send(DesktopPreviewPacket::Ended);
    });

    let replaced = {
        let mut guard = state.calls.preview.lock().await;
        if state.calls.preview_gen.load(Ordering::Acquire) != gen {
            cancel.cancel();
            drop(guard);
            let _ = timeout(TEARDOWN_TIMEOUT, task).await;
            finish_boot(state.calls.preview.clone(), boot_done_tx).await;
            return Err("preview_superseded".into());
        }
        if guard.retiring.as_ref().is_some_and(|(id, _)| *id == gen) {
            guard.retiring = None;
        }
        let _ = boot_done_tx.send(true);
        guard.current.replace(PreviewSession {
            generation: gen,
            cancel,
            flow,
            task,
        })
    };
    if let Some(old) = replaced {
        old.cancel.cancel();
        let _ = timeout(TEARDOWN_TIMEOUT, old.task).await;
    }
    Ok(gen)
}

#[tauri::command]
pub async fn call_preview_ack(state: State<'_, Desktop>, generation: u64) -> Result<(), String> {
    let guard = state.calls.preview.lock().await;
    if let Some(session) = guard
        .current
        .as_ref()
        .filter(|s| s.generation == generation)
    {
        session.flow.ack();
    }
    Ok(())
}

#[tauri::command]
pub async fn call_preview_set_visible(
    state: State<'_, Desktop>,
    generation: u64,
    visible: bool,
    seq: Option<u64>,
) -> Result<(), String> {
    let guard = state.calls.preview.lock().await;
    if let Some(session) = guard
        .current
        .as_ref()
        .filter(|s| s.generation == generation)
    {
        session.flow.set_visible(visible, seq);
    }
    Ok(())
}

#[tauri::command]
pub async fn call_preview_stop(
    state: State<'_, Desktop>,
    generation: Option<u64>,
) -> Result<(), String> {
    state.calls.stop_preview_if(generation).await;
    Ok(())
}

fn validate_optional_devices(devices: Option<DeviceSelection>) -> Result<DeviceSelection, String> {
    let devices = devices.unwrap_or_default();
    if let Some(camera_id) = devices.camera_device_id.as_deref() {
        let _ = validate_camera_id_syntax(Some(camera_id))?;
    }
    Ok(devices)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn call_dial(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    request_id: String,
    contact_id: String,
    options: DialOptions,
    devices: Option<DeviceSelection>,
) -> Result<CallStartResponse, String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&request_id, "requestId", MAX_REQUEST_ID_LEN)?;
    validate_non_empty_id(&contact_id, "contactId", MAX_ID_LEN)?;
    let devices = validate_optional_devices(devices)?;
    state.calls.stop_preview().await;
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let early_open = EarlyOpenSpec {
        prewarm_audio: options.muted != Some(true),
        early_camera: options.call_type == CallType::Video && options.camera_enabled != Some(false),
        devices,
    };
    let result = send_actor_command_with_early_open(
        &tx,
        CallCommand::Dial {
            request_id,
            target: CallTarget::Direct { contact_id },
            call_type: options.call_type,
            camera_enabled: options.camera_enabled,
            muted: options.muted,
        },
        Some(early_open),
    )
    .await?;
    let call_id = result.call_id.ok_or_else(|| "invalid_event".to_string())?;
    Ok(CallStartResponse { call_id })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn call_conference_start(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    request_id: String,
    group_id: String,
    invitees: Vec<String>,
    options: DialOptions,
    devices: Option<DeviceSelection>,
) -> Result<CallStartResponse, String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&request_id, "requestId", MAX_REQUEST_ID_LEN)?;
    validate_non_empty_id(&group_id, "groupId", MAX_ID_LEN)?;
    if invitees.is_empty() || invitees.len() > MAX_INVITEES {
        return Err("Select between 1 and 100 invitees".into());
    }
    for invitee in &invitees {
        validate_non_empty_id(invitee, "invitee", MAX_ID_LEN)?;
    }
    let devices = validate_optional_devices(devices)?;
    state.calls.stop_preview().await;
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let early_open = EarlyOpenSpec {
        prewarm_audio: options.muted != Some(true),
        early_camera: options.call_type == CallType::Video && options.camera_enabled != Some(false),
        devices,
    };
    let result = send_actor_command_with_early_open(
        &tx,
        CallCommand::Dial {
            request_id,
            target: CallTarget::Conference { group_id, invitees },
            call_type: options.call_type,
            camera_enabled: options.camera_enabled,
            muted: options.muted,
        },
        Some(early_open),
    )
    .await?;
    let call_id = result.call_id.ok_or_else(|| "invalid_event".to_string())?;
    Ok(CallStartResponse { call_id })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn call_conference_join(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    request_id: String,
    invitation_id: String,
    invitation_revision: u32,
    options: JoinOptions,
    devices: Option<DeviceSelection>,
) -> Result<CallStartResponse, String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&request_id, "requestId", MAX_REQUEST_ID_LEN)?;
    validate_non_empty_id(&invitation_id, "invitationId", MAX_ID_LEN)?;
    let devices = validate_optional_devices(devices)?;
    state.calls.stop_preview().await;
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let early_open = EarlyOpenSpec {
        prewarm_audio: options.muted != Some(true),
        early_camera: options.camera_enabled == Some(true),
        devices,
    };
    let result = send_actor_command_with_early_open(
        &tx,
        CallCommand::Join {
            request_id,
            invitation_id,
            invitation_revision,
            camera_enabled: options.camera_enabled,
            muted: options.muted,
        },
        Some(early_open),
    )
    .await?;
    let call_id = result.call_id.ok_or_else(|| "invalid_event".to_string())?;
    Ok(CallStartResponse { call_id })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn call_answer(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    request_id: String,
    call_id: String,
    expected_revision: u32,
    options: AnswerOptions,
    devices: Option<DeviceSelection>,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&request_id, "requestId", MAX_REQUEST_ID_LEN)?;
    validate_non_empty_id(&call_id, "callId", MAX_ID_LEN)?;
    let devices = validate_optional_devices(devices)?;
    state.calls.stop_preview().await;
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let early_open = EarlyOpenSpec {
        prewarm_audio: options.muted != Some(true),
        early_camera: options.camera_enabled == Some(true),
        devices,
    };
    send_actor_command_with_early_open(
        &tx,
        CallCommand::Answer {
            request_id,
            call_id,
            expected_revision,
            camera_enabled: options.camera_enabled,
            muted: options.muted,
        },
        Some(early_open),
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn call_reject(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    request_id: String,
    call_id: String,
    expected_revision: u32,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&request_id, "requestId", MAX_REQUEST_ID_LEN)?;
    validate_non_empty_id(&call_id, "callId", MAX_ID_LEN)?;
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    send_actor_command(
        &tx,
        CallCommand::Reject {
            request_id,
            call_id,
            expected_revision,
        },
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn call_invite(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    request_id: String,
    call_id: String,
    contact_ids: Vec<String>,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&request_id, "requestId", MAX_REQUEST_ID_LEN)?;
    validate_non_empty_id(&call_id, "callId", MAX_ID_LEN)?;
    if contact_ids.is_empty() || contact_ids.len() > MAX_INVITEES {
        return Err("Select between 1 and 100 contacts".into());
    }
    for contact_id in &contact_ids {
        validate_non_empty_id(contact_id, "contactId", MAX_ID_LEN)?;
    }
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    send_actor_command(
        &tx,
        CallCommand::Invite {
            request_id,
            call_id,
            contact_ids,
        },
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn call_set_mute(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    request_id: String,
    call_id: String,
    muted: bool,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&request_id, "requestId", MAX_REQUEST_ID_LEN)?;
    validate_non_empty_id(&call_id, "callId", MAX_ID_LEN)?;
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let _ = tx.send(ActorRequest::SetLocalMute { muted });
    if let Err(error) = send_actor_command(
        &tx,
        CallCommand::Mute {
            request_id,
            call_id,
            muted,
        },
    )
    .await
    {
        let _ = tx.send(ActorRequest::SetLocalMute { muted: !muted });
        return Err(error);
    }
    Ok(())
}

#[tauri::command]
pub async fn call_set_camera(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    request_id: String,
    call_id: String,
    enabled: bool,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&request_id, "requestId", MAX_REQUEST_ID_LEN)?;
    validate_non_empty_id(&call_id, "callId", MAX_ID_LEN)?;
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    if !enabled {
        // Stop local camera eagerly before sending `call.camera(false)` so the daemon's
        // interleaved `track.updated(active: false)` never respawns FFmpeg.
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ActorRequest::SetLocalCamera {
            enabled: false,
            reply: reply_tx,
        })
        .map_err(|_| "not_connected".to_string())?;
        let _ = reply_rx.await;
    }
    send_actor_command(
        &tx,
        CallCommand::Camera {
            request_id,
            call_id,
            enabled,
        },
    )
    .await?;
    if enabled {
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(ActorRequest::SetLocalCamera {
            enabled: true,
            reply: reply_tx,
        })
        .map_err(|_| "not_connected".to_string())?;
        reply_rx.await.map_err(|_| "closed".to_string())??;
    }
    Ok(())
}

#[tauri::command]
pub async fn call_set_early_camera(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    call_id: String,
    enabled: bool,
    devices: Option<DeviceSelection>,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&call_id, "callId", MAX_ID_LEN)?;
    let devices = validate_optional_devices(devices)?;
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let (reply_tx, reply_rx) = oneshot::channel();
    tx.send(ActorRequest::SetEarlyCamera {
        call_id,
        enabled,
        devices,
        reply: reply_tx,
    })
    .map_err(|_| "not_connected".to_string())?;
    reply_rx.await.map_err(|_| "closed".to_string())?
}

#[tauri::command]
pub async fn call_set_speaker_muted(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    muted: bool,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    if let Ok(tx) = state.calls.sender(&connection_id, &account_id).await {
        let _ = tx.send(ActorRequest::SetSpeakerMuted { muted });
    }
    Ok(())
}

#[tauri::command]
pub async fn call_switch_devices(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    selection: DeviceSelection,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    if let Some(camera_id) = selection.camera_device_id.as_deref() {
        let _ = validate_camera_id_syntax(Some(camera_id))?;
    }
    let Ok(tx) = state.calls.sender(&connection_id, &account_id).await else {
        return Ok(());
    };
    let (reply_tx, reply_rx) = oneshot::channel();
    tx.send(ActorRequest::SwitchDevices {
        selection,
        reply: reply_tx,
    })
    .map_err(|_| "not_connected".to_string())?;
    reply_rx.await.map_err(|_| "closed".to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn call_end(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    kind: String,
    request_id: String,
    call_id: String,
    expected_revision: u32,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&request_id, "requestId", MAX_REQUEST_ID_LEN)?;
    validate_non_empty_id(&call_id, "callId", MAX_ID_LEN)?;
    let command = match kind.as_str() {
        "call.cancel" => CallCommand::Cancel {
            request_id,
            call_id,
            expected_revision,
        },
        "call.hangup" => CallCommand::Hangup {
            request_id,
            call_id,
            expected_revision,
        },
        _ => return Err("Invalid call end action".into()),
    };
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    send_actor_command(&tx, command).await?;
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn call_attach_media(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    call_id: String,
    call_type: CallType,
    initial_muted: bool,
    initial_camera_enabled: bool,
    devices: DeviceSelection,
    speaker_muted: bool,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    validate_non_empty_id(&call_id, "callId", MAX_ID_LEN)?;
    if let Some(camera_id) = devices.camera_device_id.as_deref() {
        let _ = validate_camera_id_syntax(Some(camera_id))?;
    }
    state.calls.stop_preview().await;
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let (reply_tx, reply_rx) = oneshot::channel();
    tx.send(ActorRequest::AttachMedia(Box::new(AttachMediaRequest {
        call_id,
        call_type,
        initial_muted,
        initial_camera_enabled,
        devices,
        speaker_muted,
        reply: reply_tx,
    })))
    .map_err(|_| "not_connected".to_string())?;
    timeout(ATTACH_TIMEOUT, reply_rx)
        .await
        .map_err(|_| "media_attach_failed".to_string())?
        .map_err(|_| "closed".to_string())?
}

#[tauri::command]
pub async fn call_stop_local_media(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    call_id: Option<String>,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    if let Some(cid) = call_id.as_deref() {
        validate_non_empty_id(cid, "callId", MAX_ID_LEN)?;
    }
    if let Ok(tx) = state.calls.sender(&connection_id, &account_id).await {
        let _ = tx.send(ActorRequest::StopLocalMedia { call_id });
    }
    Ok(())
}

#[tauri::command]
pub async fn call_stop_media(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    call_id: Option<String>,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    if let Some(cid) = call_id.as_deref() {
        validate_non_empty_id(cid, "callId", MAX_ID_LEN)?;
    }
    if let Ok(tx) = state.calls.sender(&connection_id, &account_id).await {
        let _ = tx.send(ActorRequest::StopMedia { call_id });
    }
    Ok(())
}

#[tauri::command]
pub async fn call_video_ack(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    if let Ok(tx) = state.calls.sender(&connection_id, &account_id).await {
        let _ = tx.send(ActorRequest::VideoFrameAck);
    }
    Ok(())
}

#[tauri::command]
pub async fn call_set_video_visible(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
    visible: bool,
    seq: Option<u64>,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    if let Ok(tx) = state.calls.sender(&connection_id, &account_id).await {
        let _ = tx.send(ActorRequest::SetVideoVisible { visible, seq });
    }
    Ok(())
}

#[tauri::command]
pub fn call_set_fullscreen(window: tauri::WebviewWindow, enabled: bool) -> Result<bool, String> {
    window
        .set_fullscreen(enabled)
        .map_err(|error| error.to_string())?;
    Ok(window.is_fullscreen().unwrap_or(enabled))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use wechat_call_contracts::call_types::{
        CallAudioFormat, CallCapabilities, CallDirection, CallKind, CallState, CallView,
        CallsAvailability, CALL_PROTOCOL_VERSION,
    };

    #[test]
    fn ipc_camera_validation_enforces_strict_platform_rules() {
        assert_eq!(validate_camera_id_syntax(None).unwrap(), CameraSource::Auto);
        assert_eq!(
            validate_camera_id_syntax(Some("  ")).unwrap(),
            CameraSource::Auto
        );
        #[cfg(target_os = "linux")]
        {
            assert_eq!(
                validate_camera_id_syntax(Some("/dev/video0")).unwrap(),
                CameraSource::Device("/dev/video0".into())
            );
            for bad in [
                "/etc/passwd",
                "/dev/sda",
                "/dev/video",
                "/dev/video0/../sda",
                "http://127.0.0.1/x",
                "0",
            ] {
                assert!(
                    validate_camera_id_syntax(Some(bad)).is_err(),
                    "expected {bad:?} to be rejected on Linux"
                );
            }
        }
        #[cfg(target_os = "macos")]
        {
            assert_eq!(
                validate_camera_id_syntax(Some("0")).unwrap(),
                CameraSource::Device("0".into())
            );
            for bad in ["0:0", ":0", "Capture screen 0", "/dev/video0"] {
                assert!(
                    validate_camera_id_syntax(Some(bad)).is_err(),
                    "expected {bad:?} to be rejected on macOS"
                );
            }
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                validate_camera_id_syntax(Some("Integrated Camera")).unwrap(),
                CameraSource::Device("Integrated Camera".into())
            );
            for bad in ["video=cam:0", "C:\\Windows\\cmd.exe", "cam\"name"] {
                assert!(
                    validate_camera_id_syntax(Some(bad)).is_err(),
                    "expected {bad:?} to be rejected on Windows"
                );
            }
        }
        for bad in [
            "file:/etc/passwd",
            "FILE:/tmp/a.mp4",
            "test",
            "off",
            "none",
            "-i",
            "cam\n0",
            &"a".repeat(MAX_CAMERA_ID_LEN + 1),
        ] {
            assert!(
                validate_camera_id_syntax(Some(bad)).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn account_id_validation_rejects_traversal_and_control_chars() {
        assert!(validate_account_id("acct_1-dev.local").is_ok());
        for bad in ["", "../etc", "a/b", "a b", "a\0b", &"x".repeat(129)] {
            assert!(
                validate_account_id(bad).is_err(),
                "expected {bad:?} to fail"
            );
        }
    }

    #[tokio::test]
    async fn actor_strips_owner_token_and_forwards_interleaved_state_events() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let hello = CallEvent::Hello {
                protocol_version: CALL_PROTOCOL_VERSION,
                client_id: "desktop-test".into(),
                capabilities: CallCapabilities {
                    direct_audio: true,
                    direct_video: true,
                    ..CallCapabilities::default()
                },
                availability: CallsAvailability::default(),
                current_offer: None,
                current_pending_offer: None,
                current_call: None,
                audio_format: CallAudioFormat::default(),
                video_capabilities: None,
                conference_invitations: vec![],
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();

            let Message::Text(cmd_text) = ws.next().await.unwrap().unwrap() else {
                panic!("expected text command");
            };
            let cmd: Value = serde_json::from_str(&cmd_text).unwrap();
            assert_eq!(cmd["type"], "call.dial");
            let req_id = cmd["requestId"].as_str().unwrap().to_owned();

            // Interleaved call.state arrives BEFORE command.result.
            let state_evt = CallEvent::State {
                call: CallView {
                    call_id: "call-42".into(),
                    revision: 1,
                    kind: CallKind::Direct,
                    call_type: CallType::Voice,
                    direction: CallDirection::Outgoing,
                    state: CallState::Dialing,
                    owned_by_this_client: true,
                    group_id: None,
                    participants: vec![],
                    controls: vec![],
                },
            };
            ws.send(Message::Text(
                serde_json::to_string(&state_evt).unwrap().into(),
            ))
            .await
            .unwrap();

            // command.result carries secret ownerToken.
            let result_evt = CallEvent::CommandResult {
                request_id: req_id,
                status: CallCommandStatus::Accepted,
                call_id: Some("call-42".into()),
                owner_token: Some("secret-owner-token-never-expose".into()),
                code: None,
            };
            ws.send(Message::Text(
                serde_json::to_string(&result_evt).unwrap().into(),
            ))
            .await
            .unwrap();

            let _ = ws.next().await;
        });

        let endpoint = CallEndpoint {
            http: reqwest::Client::new(),
            base: reqwest::Url::parse(&format!("http://{address}/")).unwrap(),
            token: "synthetic-token".into(),
            account: "acc".into(),
        };
        let (control, _hello) = ControlClient::connect(&endpoint).await.unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();

        let captured = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let captured_clone = captured.clone();
        let channel = Channel::new(move |body| {
            if let tauri::ipc::InvokeResponseBody::Json(text) = body {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    captured_clone.lock().unwrap().push(value);
                }
            }
            Ok(())
        });

        let mut initial_sounding = HashMap::new();
        initial_sounding.insert("acc".into(), "offer-7".into());
        let (sounding_tx, sounding_rx) = watch::channel(initial_sounding);
        let actor_task = tokio::spawn(run_account_actor(
            endpoint,
            None,
            control,
            rx,
            channel,
            None,
            true,
            sounding_rx,
            cancel.clone(),
        ));

        let owner = send_actor_command(
            &tx,
            CallCommand::Dial {
                request_id: "req-1".into(),
                target: CallTarget::Direct {
                    contact_id: "alice".into(),
                },
                call_type: CallType::Voice,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(owner.call_id.as_deref(), Some("call-42"));
        assert_eq!(
            owner.owner_token.as_deref(),
            Some("secret-owner-token-never-expose")
        );

        sounding_tx.send(HashMap::new()).unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
        actor_task.await.unwrap();
        server.await.unwrap();

        let packets = captured.lock().unwrap();
        assert!(
            packets
                .iter()
                .any(|p| p["type"] == "event" && p["event"]["type"] == "call.state"),
            "interleaved call.state event must not be swallowed: {packets:?}"
        );
        assert!(
            packets
                .iter()
                .any(|p| p["type"] == "osCallAlert" && p["callId"] == "offer-7"),
            "initial sounding OS alert must be forwarded to the WebView: {packets:?}"
        );
        assert!(
            packets
                .iter()
                .any(|p| p["type"] == "osCallAlert" && p["callId"].is_null()),
            "cleared sounding OS alert must be forwarded to the WebView: {packets:?}"
        );
        for packet in packets.iter() {
            let serialized = serde_json::to_string(packet).unwrap();
            assert!(
                !serialized.contains("secret-owner-token-never-expose"),
                "ownerToken leaked to IPC channel: {serialized}"
            );
        }
    }

    #[tokio::test]
    async fn preview_stop_with_stale_generation_keeps_newer_preview_alive() {
        let manager = CallManager::default();
        let gen2 = manager.preview_gen.fetch_add(2, Ordering::AcqRel) + 2;
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let task = tauri::async_runtime::spawn(async move {
            task_cancel.cancelled().await;
        });
        manager.preview.lock().await.current = Some(PreviewSession {
            generation: gen2,
            cancel: cancel.clone(),
            flow: Arc::new(PreviewFlowControl::new(true)),
            task,
        });

        // A stale stop for generation 1 must leave generation 2 running and untouched.
        manager.stop_preview_if(Some(1)).await;
        assert!(!cancel.is_cancelled());
        assert!(manager.preview.lock().await.current.is_some());
        assert_eq!(manager.preview_gen.load(Ordering::Acquire), gen2);

        // Stopping generation 2 tears it down cleanly.
        manager.stop_preview_if(Some(gen2)).await;
        assert!(cancel.is_cancelled());
        assert!(manager.preview.lock().await.current.is_none());
    }

    #[test]
    fn quantized_levels_deduplicate_idle_noise_and_detect_track_changes() {
        let mut tracks_a = BTreeMap::new();
        tracks_a.insert(10, 0.002);
        let q1 = QuantizedLevels::from_normalized(0.0, 0.0, &tracks_a);
        let mut tracks_b = BTreeMap::new();
        tracks_b.insert(10, 0.004);
        let q2 = QuantizedLevels::from_normalized(0.003, 0.004, &tracks_b);
        assert_eq!(q1, q2, "sub-step fluctuations should not resend Levels IPC");

        let mut tracks_c = BTreeMap::new();
        tracks_c.insert(10, 0.12);
        let q3 = QuantizedLevels::from_normalized(0.0, 0.0, &tracks_c);
        assert_ne!(q1, q3, "meaningful track speech must trigger Levels IPC");

        let tracks_empty = BTreeMap::new();
        let q4 = QuantizedLevels::from_normalized(0.0, 0.0, &tracks_empty);
        assert_ne!(q1, q4, "removing a track must trigger Levels IPC");
    }

    #[test]
    fn video_batch_pacing_gates_on_visibility_ack_and_stall_timeout() {
        let t0 = Instant::now();
        assert!(can_dispatch_video_batch(true, None, t0));
        assert!(!can_dispatch_video_batch(
            true,
            Some(t0),
            t0 + Duration::from_millis(500)
        ));
        assert!(can_dispatch_video_batch(
            true,
            Some(t0),
            t0 + VIDEO_ACK_TIMEOUT
        ));

        // While hidden, neither a free slot nor an elapsed stall timeout may push frames.
        assert!(!can_dispatch_video_batch(false, None, t0));
        assert!(!can_dispatch_video_batch(
            false,
            Some(t0),
            t0 + VIDEO_ACK_TIMEOUT * 4
        ));
    }

    #[test]
    fn binary_video_frame_encoders_pack_little_endian_headers_and_validate_bounds() {
        let jpeg = [0xff, 0xd8, 0xff, 0xd9];
        let remote = encode_binary_remote_frame(0x1234_5678, Some("李"), 270, &jpeg).unwrap();
        assert_eq!(
            remote,
            vec![
                BINARY_FRAME_REMOTE,
                3,
                0x78,
                0x56,
                0x34,
                0x12,
                3,
                0,
                0xe6,
                0x9d,
                0x8e,
                0xff,
                0xd8,
                0xff,
                0xd9,
            ]
        );
        assert!(encode_binary_remote_frame(1, None, 0, &[]).is_none());
        let oversized = "x".repeat(usize::from(u16::MAX) + 1);
        assert!(encode_binary_remote_frame(1, Some(&oversized), 0, &jpeg).is_none());

        let local = encode_binary_local_jpeg(&jpeg);
        assert_eq!(local, vec![BINARY_FRAME_LOCAL, 0xff, 0xd8, 0xff, 0xd9]);
    }

    #[tokio::test]
    async fn preview_flow_control_pauses_while_hidden_and_gates_single_in_flight_frame() {
        let flow = Arc::new(PreviewFlowControl::new(true));
        let now = Instant::now();
        assert!(flow.try_claim_slot(now));
        assert!(
            !flow.try_claim_slot(now + Duration::from_millis(50)),
            "second frame must wait for ack while visible"
        );

        // Ack wakes wait_for_slot immediately.
        let waiter = {
            let flow = flow.clone();
            tokio::spawn(async move {
                flow.wait_for_slot().await;
            })
        };
        tokio::task::yield_now().await;
        flow.ack();
        timeout(Duration::from_millis(200), waiter)
            .await
            .expect("ack should wake preview waiter")
            .unwrap();

        // Hiding pauses indefinitely until visible again.
        flow.set_visible(false, Some(1));
        assert!(!flow.try_claim_slot(Instant::now()));
        let hidden_waiter = {
            let flow = flow.clone();
            tokio::spawn(async move {
                flow.wait_for_slot().await;
            })
        };
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(!hidden_waiter.is_finished());

        flow.set_visible(true, Some(2));
        timeout(Duration::from_millis(200), hidden_waiter)
            .await
            .expect("set_visible(true) should resume preview")
            .unwrap();
        assert!(flow.try_claim_slot(Instant::now()));

        // Out-of-order hide with an older sequence number must be ignored so video cannot freeze.
        flow.set_visible(false, Some(1));
        flow.ack();
        assert!(flow.try_claim_slot(Instant::now()));
    }

    #[test]
    fn visibility_tracker_ignores_stale_out_of_order_updates() {
        let mut tracker = VisibilityTracker::new(true);
        // Simulate rapid hide (seq=1) -> show (seq=2) arriving in reverse order (seq=2 then seq=1).
        assert_eq!(tracker.apply(true, Some(2)), Some(false));
        assert!(tracker.is_visible());
        assert_eq!(tracker.apply(false, Some(1)), None);
        assert!(
            tracker.is_visible(),
            "stale hide must not overwrite newer show"
        );
        // Duplicate seq is also ignored.
        assert_eq!(tracker.apply(false, Some(2)), None);
        assert!(tracker.is_visible());
        // Newer seq=3 applies normally and flips hidden -> visible cleanly on seq=4.
        assert_eq!(tracker.apply(false, Some(3)), Some(false));
        assert!(!tracker.is_visible());
        assert_eq!(tracker.apply(true, Some(4)), Some(true));
        assert!(tracker.is_visible());
    }

    #[tokio::test]
    async fn concurrent_preview_stop_waits_for_teardown_without_holding_mutex() {
        let manager = Arc::new(CallManager::default());
        let gen1 = manager.preview_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let cancel = CancellationToken::new();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let task_cancel = cancel.clone();
        let task = tauri::async_runtime::spawn(async move {
            task_cancel.cancelled().await;
            let _ = release_rx.await;
        });
        manager.preview.lock().await.current = Some(PreviewSession {
            generation: gen1,
            cancel: cancel.clone(),
            flow: Arc::new(PreviewFlowControl::new(true)),
            task,
        });

        let waiter1 = {
            let mgr = manager.clone();
            tokio::spawn(async move { mgr.stop_preview().await })
        };
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(cancel.is_cancelled());
        assert!(!waiter1.is_finished());

        // The preview mutex must NOT be held across teardown wait.
        assert!(
            manager.preview.try_lock().is_ok(),
            "preview mutex must stay unlocked while awaiting teardown"
        );

        let waiter2 = {
            let mgr = manager.clone();
            tokio::spawn(async move { mgr.stop_preview().await })
        };
        tokio::time::sleep(Duration::from_millis(25)).await;
        // Even if waiter 1 is dropped/cancelled, waiter 2 still waits until FFmpeg finishes.
        waiter1.abort();
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(!waiter2.is_finished());

        let _ = release_tx.send(());
        timeout(Duration::from_millis(300), waiter2)
            .await
            .expect("second waiter should wake once teardown finishes")
            .unwrap();
        assert!(manager.preview.lock().await.current.is_none());
    }

    #[tokio::test]
    async fn pending_attach_replays_track_changes_into_receive_state() {
        use wechat_call_contracts::call_types::{
            CallTrackDirection, CallVideoCodec, CallVideoMode,
        };
        let mut audio =
            ReceiveAudio::new(AudioFormat::new(16_000, 1, 20).unwrap(), Vec::new()).unwrap();
        let mut video = ReceiveVideo::new(Vec::new());
        let cleared = Arc::new(std::sync::Mutex::new(Vec::<u32>::new()));
        let cleared_clone = cleared.clone();
        let channel = Channel::new(move |body| {
            if let InvokeResponseBody::Json(text) = body {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    if value["type"] == "trackCleared" {
                        if let Some(id) = value["trackId"].as_u64() {
                            cleared_clone.lock().unwrap().push(id as u32);
                        }
                    }
                }
            }
            Ok(())
        });

        let (reply_tx, _reply_rx) = oneshot::channel();
        let mut pending_attach = PendingAttachTask {
            request: Box::new(AttachMediaRequest {
                call_id: "call-1".into(),
                call_type: CallType::Video,
                initial_muted: false,
                initial_camera_enabled: true,
                devices: DeviceSelection::default(),
                speaker_muted: false,
                reply: reply_tx,
            }),
            audio_format: AudioFormat::new(16_000, 1, 20).unwrap(),
            media_handle: Some(AbortOnDropHandle::new(tokio::spawn(std::future::pending()))),
            media_result: None,
            audio_cancel: CancellationToken::new(),
            audio_handle: None,
            audio_result: None,
            switch: None,
            additional_replies: Vec::new(),
            pending_track_events: VecDeque::new(),
        };

        let video_track = CallTrack::Video {
            id: 65538,
            direction: CallTrackDirection::Receive,
            active: true,
            generation: 1,
            participant_id: Some("peer-1".into()),
            format: CallVideoFormat {
                codec: CallVideoCodec::Jpeg,
                mode: CallVideoMode::Transcoded,
                max_width: 640,
                max_height: 480,
                max_fps: 15,
                bitrate_kbps: None,
            },
        };
        pending_attach.buffer_track_event(&CallEvent::TrackAdded {
            call_id: "call-1".into(),
            track: video_track,
        });
        pending_attach.buffer_track_event(&CallEvent::TrackRemoved {
            call_id: "call-1".into(),
            track_id: 65538,
            generation: 1,
            reason: "ended".into(),
        });
        // Events for another call must be ignored.
        pending_attach.buffer_track_event(&CallEvent::TrackRemoved {
            call_id: "other-call".into(),
            track_id: 99999,
            generation: 1,
            reason: "ended".into(),
        });
        assert_eq!(pending_attach.pending_track_events.len(), 2);

        replay_pending_track_events(
            pending_attach.pending_track_events,
            &mut audio,
            &mut video,
            "call-1",
            &channel,
        );
        assert_eq!(*cleared.lock().unwrap(), vec![65538]);
        assert!(video.tracks().is_empty());
    }

    #[tokio::test]
    async fn cancelling_pending_attach_resolves_all_replies() {
        let mut audio_tasks = AudioTasks::default();
        let (r1, rx1) = oneshot::channel();
        let (r2, rx2) = oneshot::channel();
        let (r3, rx3) = oneshot::channel();
        let audio_cancel = CancellationToken::new();
        let mut attaching = Some(PendingAttachTask {
            request: Box::new(AttachMediaRequest {
                call_id: "call-1".into(),
                call_type: CallType::Voice,
                initial_muted: false,
                initial_camera_enabled: false,
                devices: DeviceSelection::default(),
                speaker_muted: false,
                reply: r1,
            }),
            audio_format: AudioFormat::new(16_000, 1, 20).unwrap(),
            media_handle: Some(AbortOnDropHandle::new(tokio::spawn(std::future::pending()))),
            media_result: None,
            audio_cancel: audio_cancel.clone(),
            audio_handle: Some(tokio::spawn(async { Err(anyhow::anyhow!("cancelled")) })),
            audio_result: None,
            switch: Some((DeviceSelection::default(), r3)),
            additional_replies: vec![r2],
            pending_track_events: VecDeque::new(),
        });

        cancel_attach(&mut attaching, &mut audio_tasks, Err("superseded".into()));
        assert!(attaching.is_none());
        assert!(audio_cancel.is_cancelled());
        assert_eq!(rx1.await.unwrap(), Err("superseded".into()));
        assert_eq!(rx2.await.unwrap(), Err("superseded".into()));
        assert_eq!(rx3.await.unwrap(), Err("superseded".into()));
        audio_tasks.wait_retiring().await;
    }

    #[tokio::test]
    async fn prewarm_handoff_reuses_matching_task_and_aborts_mismatches() {
        let mut audio_tasks = AudioTasks::default();
        let opts_a = AudioDeviceOptions {
            input_device: Some("mic-a".into()),
            output_device: Some("spk-a".into()),
        };
        let opts_b = AudioDeviceOptions {
            input_device: Some("mic-b".into()),
            output_device: Some("spk-a".into()),
        };

        // Matching device + call ID reuses the in-flight WarmAudio handle.
        let cancel_a = CancellationToken::new();
        let mut slot = Some(PrewarmAudio {
            request_id: "req-1".into(),
            call_id: Some("call-1".into()),
            deadline: None,
            opts: opts_a.clone(),
            audio: WarmAudio::Opening {
                cancel: cancel_a.clone(),
                handle: tokio::spawn(std::future::pending()),
            },
        });
        let matched = PrewarmAudio::take_matching(&mut slot, "call-1", &opts_a, &mut audio_tasks);
        assert!(matched.is_some());
        assert!(!cancel_a.is_cancelled());
        if let Some(WarmAudio::Opening { cancel, handle }) = matched {
            cancel.cancel();
            handle.abort();
        }

        // Mismatched device cancels and drops the pre-warmed audio handle.
        let cancel_b = CancellationToken::new();
        let mut slot = Some(PrewarmAudio {
            request_id: "req-2".into(),
            call_id: Some("call-1".into()),
            deadline: None,
            opts: opts_a,
            audio: WarmAudio::Opening {
                cancel: cancel_b.clone(),
                handle: tokio::spawn(async { Err(anyhow::anyhow!("cancelled")) }),
            },
        });
        let mismatched =
            PrewarmAudio::take_matching(&mut slot, "call-1", &opts_b, &mut audio_tasks);
        assert!(mismatched.is_none());
        assert!(cancel_b.is_cancelled());
        audio_tasks.wait_retiring().await;
    }

    #[tokio::test]
    async fn scoped_stop_media_and_stale_terminal_state_preserve_newer_call_owner_token() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let hello = CallEvent::Hello {
                protocol_version: CALL_PROTOCOL_VERSION,
                client_id: "desktop-test".into(),
                capabilities: CallCapabilities::default(),
                availability: CallsAvailability::default(),
                current_offer: None,
                current_pending_offer: None,
                current_call: None,
                audio_format: CallAudioFormat {
                    sample_rate: 16_000,
                    channels: 1,
                    frame_ms: 20,
                },
                video_capabilities: None,
                conference_invitations: Vec::new(),
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();

            // Receive Dial for call-new; emit a stale ended state for call-old right before CommandResult for call-new.
            let _ = ws.next().await.unwrap().unwrap();
            let stale_ended = CallEvent::State {
                call: CallView {
                    call_id: "call-old".into(),
                    kind: CallKind::Direct,
                    call_type: CallType::Voice,
                    direction: CallDirection::Outgoing,
                    state: CallState::Ended,
                    revision: 2,
                    owned_by_this_client: true,
                    group_id: None,
                    participants: Vec::new(),
                    controls: Vec::new(),
                },
            };
            ws.send(Message::Text(
                serde_json::to_string(&stale_ended).unwrap().into(),
            ))
            .await
            .unwrap();
            let result_new = CallEvent::CommandResult {
                request_id: "req-new".into(),
                status: CallCommandStatus::Accepted,
                call_id: Some("call-new".into()),
                owner_token: Some("token-for-call-new".into()),
                code: None,
            };
            ws.send(Message::Text(
                serde_json::to_string(&result_new).unwrap().into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await;
        });

        let endpoint = CallEndpoint {
            http: reqwest::Client::new(),
            base: reqwest::Url::parse(&format!("http://{address}/")).unwrap(),
            token: "synthetic-token".into(),
            account: "acc".into(),
        };
        let (control, _hello) = ControlClient::connect(&endpoint).await.unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let channel = Channel::new(|_| Ok(()));
        let (_sounding_tx, sounding_rx) = watch::channel(HashMap::new());
        let actor_task = tokio::spawn(run_account_actor(
            endpoint,
            None,
            control,
            rx,
            channel,
            None,
            true,
            sounding_rx,
            cancel.clone(),
        ));

        // Send a Dial for call-new AND immediately send a scoped StopMedia for call-old while Dial is pending.
        let dial_tx = tx.clone();
        let dial_handle = tokio::spawn(async move {
            send_actor_command_with_early_open(
                &dial_tx,
                CallCommand::Dial {
                    request_id: "req-new".into(),
                    target: CallTarget::Direct {
                        contact_id: "alice".into(),
                    },
                    call_type: CallType::Voice,
                    camera_enabled: Some(false),
                    muted: Some(true), // muted: skip mic pre-warm
                },
                Some(EarlyOpenSpec {
                    prewarm_audio: false,
                    early_camera: false,
                    devices: DeviceSelection::default(),
                }),
            )
            .await
        });
        tx.send(ActorRequest::StopMedia {
            call_id: Some("call-old".into()),
        })
        .unwrap();

        let owner = dial_handle.await.unwrap().unwrap();
        assert_eq!(owner.call_id.as_deref(), Some("call-new"));

        // Verify call-new's owner_token was NOT wiped: AttachMedia must NOT fail with missing_owner_token.
        let (attach_tx, attach_rx) = oneshot::channel();
        tx.send(ActorRequest::AttachMedia(Box::new(AttachMediaRequest {
            call_id: "call-new".into(),
            call_type: CallType::Voice,
            initial_muted: true,
            initial_camera_enabled: false,
            devices: DeviceSelection::default(),
            speaker_muted: false,
            reply: attach_tx,
        })))
        .unwrap();
        let attach_err = attach_rx.await.unwrap().unwrap_err();
        assert_ne!(
            attach_err, "missing_owner_token",
            "scoped StopMedia/stale ended state for call-old must preserve call-new's owner_token"
        );

        cancel.cancel();
        actor_task.await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn audio_tasks_cancel_switch_resolves_reply_and_retires_cleanly() {
        let mut tasks = AudioTasks::default();
        let (reply_tx, reply_rx) = oneshot::channel();
        let cancel = CancellationToken::new();
        tasks.switching = Some(PendingAudioSwitchTask {
            cancel: cancel.clone(),
            handle: tokio::spawn(async { Err(anyhow::anyhow!("cancelled")) }),
            reply: reply_tx,
        });
        tasks.cancel_switch("superseded");
        assert!(cancel.is_cancelled());
        assert_eq!(reply_rx.await.unwrap(), Err("superseded".into()));
        tasks.wait_retiring().await;
    }

    #[tokio::test]
    async fn camera_tasks_stop_and_retire_early_cancel_pending_and_resolve_replies() {
        use wechat_call_client::call_types::{CallVideoCodec, CallVideoMode};

        let mut camera = CameraTasks::default();
        let (r1, rx1) = oneshot::channel();
        let (r2, rx2) = oneshot::channel();
        let cancel = CancellationToken::new();
        camera.starting = Some(PendingCameraStartTask {
            call_id: "call-1".into(),
            video_gen: 1,
            camera_device_id: Some("0".into()),
            format: CallVideoFormat {
                codec: CallVideoCodec::H265,
                mode: CallVideoMode::Passthrough,
                max_width: 640,
                max_height: 480,
                max_fps: 15,
                bitrate_kbps: None,
            },
            cancel: cancel.clone(),
            handle: tokio::spawn(async { Err(anyhow::anyhow!("cancelled")) }),
            replies: vec![r1, r2],
        });

        camera.stop(None);
        assert!(cancel.is_cancelled());
        assert!(camera.starting.is_none());
        assert_eq!(rx1.await.unwrap(), Err("superseded".into()));
        assert_eq!(rx2.await.unwrap(), Err("superseded".into()));

        // Retiring an in-flight EarlyCamera cancels its boot task and awaits cleanup off-actor.
        let early_cancel = CancellationToken::new();
        let early = EarlyCamera {
            request_id: Some("req-1".into()),
            call_id: Some("call-1".into()),
            deadline: None,
            camera_device_id: Some("0".into()),
            video_in_flight_since: None,
            last_local_jpeg: None,
            pending_local_jpeg: None,
            state: EarlyCameraState::Opening {
                cancel: early_cancel.clone(),
                handle: tokio::spawn(async { Err(anyhow::anyhow!("cancelled")) }),
            },
        };
        camera.retire_early(Some(early));
        assert!(early_cancel.is_cancelled());
        if let Some(retiring) = camera.retiring.take() {
            let _ = retiring.await;
        }
    }

    #[tokio::test]
    async fn rejected_cancel_preserves_owner_token_for_connected_attach() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let hello = CallEvent::Hello {
                protocol_version: CALL_PROTOCOL_VERSION,
                client_id: "desktop-test".into(),
                capabilities: CallCapabilities::default(),
                availability: CallsAvailability::default(),
                current_offer: None,
                current_pending_offer: None,
                current_call: None,
                audio_format: CallAudioFormat {
                    sample_rate: 16_000,
                    channels: 1,
                    frame_ms: 20,
                },
                video_capabilities: None,
                conference_invitations: Vec::new(),
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();

            // 1. Accept Dial with owner_token.
            let _ = ws.next().await.unwrap().unwrap();
            let dial_ok = CallEvent::CommandResult {
                request_id: "req-dial".into(),
                status: CallCommandStatus::Accepted,
                call_id: Some("call-race".into()),
                owner_token: Some("owner-token-race".into()),
                code: None,
            };
            ws.send(Message::Text(
                serde_json::to_string(&dial_ok).unwrap().into(),
            ))
            .await
            .unwrap();

            // 2. Reject Cancel with Stale (simulating peer answering right as user hit Cancel).
            let _ = ws.next().await.unwrap().unwrap();
            let cancel_stale = CallEvent::CommandResult {
                request_id: "req-cancel".into(),
                status: CallCommandStatus::Error,
                call_id: Some("call-race".into()),
                owner_token: None,
                code: Some(wechat_call_client::call_types::CallErrorCode::Stale),
            };
            ws.send(Message::Text(
                serde_json::to_string(&cancel_stale).unwrap().into(),
            ))
            .await
            .unwrap();
            let _ = ws.next().await;
        });

        let endpoint = CallEndpoint {
            http: reqwest::Client::new(),
            base: reqwest::Url::parse(&format!("http://{address}/")).unwrap(),
            token: "synthetic-token".into(),
            account: "acc".into(),
        };
        let (control, _hello) = ControlClient::connect(&endpoint).await.unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let channel = Channel::new(|_| Ok(()));
        let (_sounding_tx, sounding_rx) = watch::channel(HashMap::new());
        let actor_task = tokio::spawn(run_account_actor(
            endpoint,
            None,
            control,
            rx,
            channel,
            None,
            true,
            sounding_rx,
            cancel.clone(),
        ));

        let owner = send_actor_command_with_early_open(
            &tx,
            CallCommand::Dial {
                request_id: "req-dial".into(),
                target: CallTarget::Direct {
                    contact_id: "alice".into(),
                },
                call_type: CallType::Voice,
                camera_enabled: Some(false),
                muted: Some(true),
            },
            Some(EarlyOpenSpec {
                prewarm_audio: false,
                early_camera: false,
                devices: DeviceSelection::default(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(owner.call_id.as_deref(), Some("call-race"));

        // Send Cancel that the server rejects as Stale.
        let cancel_err = send_actor_command(
            &tx,
            CallCommand::Cancel {
                request_id: "req-cancel".into(),
                call_id: "call-race".into(),
                expected_revision: 1,
            },
        )
        .await
        .err()
        .expect("cancel should be rejected as stale");
        assert_eq!(cancel_err, "stale");

        // Owner token must still be present so AttachMedia proceeds past owner_token lookup.
        let (attach_tx, attach_rx) = oneshot::channel();
        tx.send(ActorRequest::AttachMedia(Box::new(AttachMediaRequest {
            call_id: "call-race".into(),
            call_type: CallType::Voice,
            initial_muted: true,
            initial_camera_enabled: false,
            devices: DeviceSelection::default(),
            speaker_muted: false,
            reply: attach_tx,
        })))
        .unwrap();
        let attach_err = attach_rx.await.unwrap().unwrap_err();
        assert_ne!(
            attach_err, "missing_owner_token",
            "rejected Cancel must not wipe owner_token needed for connected AttachMedia"
        );

        cancel.cancel();
        actor_task.await.unwrap();
        server.await.unwrap();
    }
}
