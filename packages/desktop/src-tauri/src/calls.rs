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
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tauri::{
    ipc::{Channel, InvokeResponseBody, JavaScriptChannelId},
    State, Webview,
};
use tokio::{
    sync::{mpsc, oneshot, watch, Mutex},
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
    video::{
        self, extract_jpeg_frame, CameraSource, CapturedVideoFrame, LocalVideoCapture,
        RawVideoFrame, ReceiveVideo,
    },
};
use wechat_call_contracts::{
    call_types::{
        CallCommand, CallCommandStatus, CallEvent, CallReadyScope, CallState, CallTarget,
        CallTrack, CallType, CallVideoCodec, CallVideoFormat,
    },
    pcm_envelope::{
        MediaPayloadKind, WireMediaFrame, FLAG_CODEC_CONFIG, FLAG_KEYFRAME, MAX_VIDEO_PAYLOAD_BYTES,
    },
};
use wechat_calls::audio::AudioFormat;

const MAX_ID_LEN: usize = 256;
const MAX_REQUEST_ID_LEN: usize = 128;
const MAX_CAMERA_ID_LEN: usize = 256;
const MAX_INVITEES: usize = 100;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const ATTACH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PENDING_TRACK_EVENTS: usize = 256;
const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const SELF_VIEW_MIN_INTERVAL: Duration = Duration::from_millis(40);
const VIDEO_ACK_TIMEOUT: Duration = Duration::from_millis(80);
const LEVEL_INTERVAL: Duration = Duration::from_millis(80);
const HEVC_AUD_NALU: &[u8] = &[0, 0, 0, 1, 0x46, 0x01, 0x50];
const H264_AUD_NALU: &[u8] = &[0, 0, 0, 1, 0x09, 0xf0];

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
    preview: Mutex<PreviewState>,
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
    task: tauri::async_runtime::JoinHandle<()>,
}

#[derive(Default)]
struct PreviewState {
    current: Option<PreviewSession>,
    retiring: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl PreviewState {
    async fn stop_if(&mut self, matches: impl FnOnce(u64) -> bool) {
        if self
            .current
            .as_ref()
            .is_some_and(|preview| matches(preview.generation))
        {
            let preview = self.current.take().unwrap();
            preview.cancel.cancel();
            self.retiring = Some(preview.task);
        }
        // Keep the handle in shared state if an IPC caller stops waiting. No
        // camera handoff is safe until the preview task has reaped FFmpeg.
        if let Some(task) = self.retiring.as_mut() {
            let _ = task.await;
            self.retiring = None;
        }
    }
}

enum ActorRequest {
    Command {
        command: CallCommand,
        prewarm_devices: Option<DeviceSelection>,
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
        reply: oneshot::Sender<Result<(), String>>,
    },
    SwitchDevices {
        selection: DeviceSelection,
        reply: oneshot::Sender<Result<(), String>>,
    },
    StopLocalMedia,
    StopMedia,
    VideoFrameAck,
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

type VideoChannel = Channel<InvokeResponseBody>;

struct CallChannels {
    events: Channel<DesktopCallPacket>,
    video: Option<VideoChannel>,
}

impl CallManager {
    pub async fn stop_preview(&self) {
        self.stop_preview_if(None).await;
    }

    pub async fn stop_preview_if(&self, expected_generation: Option<u64>) {
        let mut preview = self.preview.lock().await;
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
        preview
            .stop_if(|gen| expected_generation.is_none_or(|expected| gen == expected))
            .await;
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
            |cameras: Vec<video::CameraDevice>| cameras.iter().any(|cam| cam.id == *id);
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

/// Drop blocking video subprocesses (`LocalVideoCapture` / `SelfViewDecoder`) off Tokio worker threads.
async fn stop_video_handles(video: Option<LocalVideoCapture>, self_view: Option<SelfViewDecoder>) {
    if video.is_none() && self_view.is_none() {
        return;
    }
    let _ = tokio::task::spawn_blocking(move || {
        drop(self_view);
        drop(video);
    })
    .await;
}

/// Optional secondary FFmpeg decoder that turns outgoing Annex-B H.264/H.265 frames
/// into low-resolution self-view JPEGs without opening the camera twice.
struct SelfViewDecoder {
    child: Option<Child>,
    stop: Arc<AtomicBool>,
    input_tx: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    latest_output: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    writer: Option<JoinHandle<()>>,
    reader: Option<JoinHandle<()>>,
    wait_for_keyframe: bool,
}

impl SelfViewDecoder {
    fn start(ffmpeg: &Path, codec: CallVideoCodec) -> Option<Self> {
        let (input_fmt, aud_nalu) = match codec {
            CallVideoCodec::H264 => ("h264", H264_AUD_NALU),
            CallVideoCodec::H265 => ("hevc", HEVC_AUD_NALU),
            CallVideoCodec::Jpeg => return None,
        };
        let mut cmd = Command::new(ffmpeg);
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-fflags",
            "+genpts",
            "-flags",
            "low_delay",
            "-probesize",
            "32",
            "-analyzeduration",
            "0",
            "-threads",
            "1",
            "-f",
            input_fmt,
            "-i",
            "pipe:0",
            "-vf",
            // Outgoing H.264/H.265 frames from LocalVideoCapture are pre-rotated 90° CCW
            // for mobile/conference WeChat wire compatibility; undo that (+90° CW) for self-view
            // and convert to full-range YUV so FFmpeg 7.1/8.0 strict MJPEG accepts every frame.
            "transpose=1,scale=w='min(iw,640)':h='min(ih,480)':force_original_aspect_ratio=decrease:out_range=full,scale=trunc(iw/2)*2:trunc(ih/2)*2:out_range=full",
            "-strict",
            "unofficial",
            "-c:v",
            "mjpeg",
            "-pix_fmt",
            "yuv420p",
            "-color_range",
            "pc",
            "-q:v",
            "6",
            "-flush_packets",
            "1",
            "-f",
            "mjpeg",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().ok()?;
        let kill_child = |mut c: Child| {
            let _ = c.kill();
            let _ = c.wait();
        };
        let Some(mut stdin) = child.stdin.take() else {
            kill_child(child);
            return None;
        };
        let Some(mut stdout) = child.stdout.take() else {
            kill_child(child);
            return None;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (input_tx, input_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(8);
        let latest_output = Arc::new(std::sync::Mutex::new(None));
        let reader_output = latest_output.clone();

        let writer_stop = stop.clone();
        let Ok(writer) = std::thread::Builder::new()
            .name("desktop-selfview-in".into())
            .spawn(move || {
                while !writer_stop.load(Ordering::Acquire) {
                    let Ok(bytes) = input_rx.recv() else {
                        break;
                    };
                    if stdin.write_all(&bytes).is_err()
                        || stdin.write_all(aud_nalu).is_err()
                        || stdin.flush().is_err()
                    {
                        break;
                    }
                }
            })
        else {
            kill_child(child);
            return None;
        };

        let reader_stop = stop.clone();
        let Ok(reader) = std::thread::Builder::new()
            .name("desktop-selfview-out".into())
            .spawn(move || {
                let mut buf = Vec::with_capacity(32 * 1024);
                let mut chunk = [0u8; 8192];
                while !reader_stop.load(Ordering::Acquire) {
                    let n = match stdout.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&chunk[..n]);
                    while let Some(frame) = extract_jpeg_frame(&mut buf) {
                        if frame.len() <= MAX_VIDEO_PAYLOAD_BYTES {
                            if let Ok(mut guard) = reader_output.lock() {
                                *guard = Some(frame);
                            }
                        }
                    }
                }
            })
        else {
            stop.store(true, Ordering::Release);
            drop(input_tx);
            kill_child(child);
            let _ = writer.join();
            return None;
        };

        Some(Self {
            child: Some(child),
            stop,
            input_tx: Some(input_tx),
            latest_output,
            writer: Some(writer),
            reader: Some(reader),
            wait_for_keyframe: true,
        })
    }

    fn feed(&mut self, frame: &CapturedVideoFrame) {
        let is_idr_with_config = frame.flags & (FLAG_KEYFRAME | FLAG_CODEC_CONFIG)
            == (FLAG_KEYFRAME | FLAG_CODEC_CONFIG);
        if self.wait_for_keyframe && !is_idr_with_config {
            return;
        }
        let Some(tx) = &self.input_tx else {
            return;
        };
        match tx.try_send(frame.bytes.clone()) {
            Ok(()) => self.wait_for_keyframe = false,
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                self.wait_for_keyframe = true;
            }
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                self.input_tx = None;
            }
        }
    }

    fn drain_latest(&mut self) -> Option<Vec<u8>> {
        self.latest_output
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    }
}

impl Drop for SelfViewDecoder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.input_tx.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.writer.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }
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

fn encode_remote_video_packet(frame: &RawVideoFrame) -> Option<Vec<u8>> {
    let participant = frame.participant_id.as_deref().unwrap_or("").as_bytes();
    let participant_len = u16::try_from(participant.len()).ok()?;
    let mut packet = Vec::with_capacity(8 + participant.len() + frame.jpeg.len());
    let rotation_code = match frame.rotation_degrees {
        90 => 1,
        180 => 2,
        270 => 3,
        _ => 0,
    };
    packet.extend_from_slice(&[1, rotation_code]);
    packet.extend_from_slice(&frame.track_id.to_le_bytes());
    packet.extend_from_slice(&participant_len.to_le_bytes());
    packet.extend_from_slice(participant);
    packet.extend_from_slice(&frame.jpeg);
    Some(packet)
}

fn can_dispatch_video_batch(in_flight: u8, in_flight_since: Option<Instant>, now: Instant) -> bool {
    in_flight < 2
        || in_flight_since
            .is_some_and(|since| now.saturating_duration_since(since) >= VIDEO_ACK_TIMEOUT)
}

fn stop_audio_handle(audio: Option<LocalAudio>) {
    if let Some(mut audio) = audio {
        audio.request_stop();
        tokio::spawn(async move {
            let _ = audio.stop().await;
        });
    }
}

struct ActiveMediaState {
    call_id: String,
    call_type: CallType,
    media: MediaClient,
    audio_format: AudioFormat,
    local_audio: Option<LocalAudio>,
    local_video: Option<LocalVideoCapture>,
    video_gen: u64,
    active_video_format: Option<CallVideoFormat>,
    self_view: Option<SelfViewDecoder>,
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
    video_in_flight: u8,
    video_in_flight_since: Option<Instant>,
}

impl ActiveMediaState {
    fn flush_video_frames(
        &mut self,
        channel: &Channel<DesktopCallPacket>,
        video: Option<&VideoChannel>,
    ) {
        let now = Instant::now();
        if !can_dispatch_video_batch(self.video_in_flight, self.video_in_flight_since, now) {
            return;
        }
        if self
            .video_in_flight_since
            .is_some_and(|since| now.saturating_duration_since(since) >= VIDEO_ACK_TIMEOUT)
        {
            self.reset_video_ack();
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
        self.video_in_flight += 1;
        self.video_in_flight_since.get_or_insert(now);
        for frame in remote_frames {
            if let Some(video) = video {
                if let Some(packet) = encode_remote_video_packet(&frame) {
                    let _ = video.send(InvokeResponseBody::Raw(packet));
                }
            } else {
                let _ = channel.send(DesktopCallPacket::RemoteFrame {
                    track_id: frame.track_id,
                    participant_id: frame.participant_id,
                    rotation_degrees: frame.rotation_degrees,
                    jpeg: STANDARD.encode(&frame.jpeg),
                });
            }
        }
        if let Some(jpeg) = local_jpeg {
            if let Some(video) = video {
                let mut packet = Vec::with_capacity(1 + jpeg.len());
                packet.push(2);
                packet.extend_from_slice(&jpeg);
                let _ = video.send(InvokeResponseBody::Raw(packet));
            } else {
                let _ = channel.send(DesktopCallPacket::LocalJpeg {
                    jpeg: STANDARD.encode(&jpeg),
                });
            }
        }
    }

    fn reset_video_ack(&mut self) {
        self.video_in_flight = 0;
        self.video_in_flight_since = None;
    }

    fn stop_local_audio(&mut self) {
        self.local_media_stopped = true;
        stop_audio_handle(self.local_audio.take());
        self.mic_level.reset();
        self.speaker_level.reset();
    }

    fn video_track_is_active(&self) -> bool {
        matches!(
            self.media.video_send_track.as_ref(),
            Some(CallTrack::Video { active: true, .. })
        )
    }

    async fn close(mut self) {
        self.stop_local_audio();
        let _ = timeout(Duration::from_secs(2), self.media.socket.close(None)).await;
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
    send_actor_command_with_devices(tx, command, None).await
}

async fn send_actor_command_with_devices(
    tx: &mpsc::UnboundedSender<ActorRequest>,
    command: CallCommand,
    prewarm_devices: Option<DeviceSelection>,
) -> Result<OwnerResult, String> {
    let (reply_tx, reply_rx) = oneshot::channel();
    tx.send(ActorRequest::Command {
        command,
        prewarm_devices,
        reply: reply_tx,
    })
    .map_err(|_| "not_connected".to_string())?;
    match timeout(COMMAND_TIMEOUT, reply_rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err("closed".into()),
        Err(_) => Err("outcome_unknown".into()),
    }
}

struct PendingKeyframeTask {
    call_id: String,
    video_gen: u64,
    handle: tokio::task::JoinHandle<(LocalVideoCapture, Result<()>)>,
}

type CameraHandles = (LocalVideoCapture, Option<SelfViewDecoder>);

struct PendingCameraStartTask {
    call_id: String,
    video_gen: u64,
    format: CallVideoFormat,
    cancel: CancellationToken,
    handle: tokio::task::JoinHandle<Result<CameraHandles>>,
    replies: Vec<MediaReply>,
}

fn spawn_camera_capture(
    camera_id: Option<String>,
    format: CallVideoFormat,
    ffmpeg: Option<PathBuf>,
    retire: Option<tokio::task::JoinHandle<()>>,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<Result<CameraHandles>> {
    tokio::spawn(async move {
        if let Some(retire) = retire {
            let _ = retire.await;
        }
        tokio::task::spawn_blocking(move || {
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            let source = resolve_verified_camera_source(camera_id.as_deref(), ffmpeg.as_deref())
                .map_err(|message| anyhow::anyhow!(message))?;
            anyhow::ensure!(!cancel.is_cancelled(), "camera startup superseded");
            let compressed = format.codec != CallVideoCodec::Jpeg;
            let capture = LocalVideoCapture::start_with_self_view(
                &source,
                format,
                ffmpeg.as_deref(),
                compressed,
            )?;
            let self_view = if compressed && !capture.has_native_self_view() {
                ffmpeg
                    .as_deref()
                    .and_then(|path| SelfViewDecoder::start(path, format.codec))
            } else {
                None
            };
            Ok((capture, self_view))
        })
        .await
        .context("camera capture task panicked")?
    })
}

#[derive(Default)]
struct CameraTasks {
    starting: Option<PendingCameraStartTask>,
    keyframe: Option<PendingKeyframeTask>,
    retiring: Option<tokio::task::JoinHandle<()>>,
}

impl CameraTasks {
    fn stop(&mut self, state: Option<&mut ActiveMediaState>) {
        let (mut capture, mut self_view) = if let Some(state) = state {
            state.video_gen = state.video_gen.wrapping_add(1);
            state.active_video_format = None;
            state.pending_local_jpeg = None;
            (state.local_video.take(), state.self_view.take())
        } else {
            (None, None)
        };
        let starting = self.starting.take().map(|task| {
            task.cancel.cancel();
            for reply in task.replies {
                let _ = reply.send(Err("superseded".into()));
            }
            task.handle
        });
        let keyframe = self.keyframe.take();
        if starting.is_none() && keyframe.is_none() && capture.is_none() && self_view.is_none() {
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
                if let Ok(Ok((video, decoder))) = handle.await {
                    capture = Some(video);
                    self_view = decoder;
                }
            }
            if let Some(task) = keyframe {
                if let Ok((video, _)) = task.handle.await {
                    capture = Some(video);
                }
            }
            let _ = tokio::task::spawn_blocking(move || {
                drop(self_view);
                drop(capture);
            })
            .await;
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
        if !replacing_device {
            if let Some(task) = self.starting.as_mut().filter(|task| task.format == format) {
                task.replies.retain(|reply| !reply.is_closed());
                if let Some(reply) = reply {
                    task.replies.push(reply);
                }
                return;
            }
            if state.active_video_format == Some(format)
                && (state.local_video.is_some() || self.keyframe.is_some())
            {
                if let Some(reply) = reply {
                    let _ = reply.send(Ok(()));
                }
                return;
            }
        }
        self.stop(Some(state));
        let cancel = CancellationToken::new();
        let handle = spawn_camera_capture(
            state.devices.camera_device_id.clone(),
            format,
            ffmpeg,
            self.retiring.take(),
            cancel.clone(),
        );
        self.starting = Some(PendingCameraStartTask {
            call_id: state.call_id.clone(),
            video_gen: state.video_gen,
            format,
            cancel,
            handle,
            replies: reply.into_iter().collect(),
        });
    }
}

fn audio_options(devices: &DeviceSelection) -> AudioDeviceOptions {
    AudioDeviceOptions {
        input_device: sanitize_device_id(devices.input_device_id.as_deref()),
        output_device: sanitize_device_id(devices.output_device_id.as_deref()),
    }
}

type AudioOpenTask = AbortOnDropHandle<Result<LocalAudio>>;

fn spawn_audio_open(opts: AudioDeviceOptions) -> AudioOpenTask {
    AbortOnDropHandle::new(tokio::spawn(async move { LocalAudio::open(&opts).await }))
}

enum WarmAudio {
    Opening(AudioOpenTask),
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
    fn stop(warm: Option<Self>) {
        if let Some(Self {
            audio: WarmAudio::Ready(audio),
            ..
        }) = warm
        {
            stop_audio_handle(Some(audio));
        }
        // Dropping an Opening handle aborts the async open. Any already-running
        // blocking AudioSession startup drops its result when it finishes.
    }

    fn take_matching(
        slot: &mut Option<Self>,
        call_id: &str,
        opts: &AudioDeviceOptions,
    ) -> Option<WarmAudio> {
        let warm = slot.take()?;
        if warm.opts == *opts && warm.call_id.as_deref().is_none_or(|id| id == call_id) {
            return Some(warm.audio);
        }
        Self::stop(Some(warm));
        None
    }
}

async fn acquire_audio(warm: Option<WarmAudio>, opts: AudioDeviceOptions) -> Result<LocalAudio> {
    match warm {
        Some(WarmAudio::Ready(audio)) => Ok(audio),
        Some(WarmAudio::Opening(task)) => task.await.context("audio startup task panicked")?,
        None => LocalAudio::open(&opts).await,
    }
}

type AttachedMedia = (MediaClient, Result<LocalAudio>);

struct PendingAttachTask {
    request: Box<AttachMediaRequest>,
    audio_format: AudioFormat,
    handle: AbortOnDropHandle<Result<AttachedMedia>>,
    switch: Option<(DeviceSelection, MediaReply)>,
    additional_replies: Vec<MediaReply>,
    pending_track_events: VecDeque<CallEvent>,
}

impl PendingAttachTask {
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

fn cancel_attach(attaching: &mut Option<PendingAttachTask>, outcome: Result<(), String>) {
    if let Some(task) = attaching.take() {
        drop(task.handle);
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

struct PendingAudioSwitchTask {
    handle: AudioOpenTask,
    reply: MediaReply,
}

struct PendingCommand {
    reply: oneshot::Sender<Result<OwnerResult, String>>,
    can_acquire_media: bool,
}

fn switch_media_devices(
    state: &mut ActiveMediaState,
    selection: DeviceSelection,
    reply: MediaReply,
    audio_switch: &mut Option<PendingAudioSwitchTask>,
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
        if let Some(old) = audio_switch.take() {
            let _ = old.reply.send(Err("superseded".into()));
        }
        if state
            .local_audio
            .as_ref()
            .is_some_and(|audio| audio.options == opts)
        {
            let _ = audio_reply.send(Ok(()));
        } else {
            *audio_switch = Some(PendingAudioSwitchTask {
                handle: spawn_audio_open(opts),
                reply: audio_reply,
            });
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
/// correlations, and optional connected media loop.
async fn run_account_actor(
    endpoint: CallEndpoint,
    ffmpeg: Option<PathBuf>,
    mut control: ControlClient,
    mut requests: mpsc::UnboundedReceiver<ActorRequest>,
    channels: CallChannels,
    mut sounding_rx: watch::Receiver<HashMap<String, String>>,
    cancel: CancellationToken,
) {
    let CallChannels {
        events: channel,
        video: video_channel,
    } = channels;
    let mut pending: HashMap<String, PendingCommand> = HashMap::new();
    let mut owner_tokens: HashMap<String, String> = HashMap::new();
    let mut active_media: Option<ActiveMediaState> = None;
    let mut attaching: Option<PendingAttachTask> = None;
    let mut audio_switch: Option<PendingAudioSwitchTask> = None;
    let mut prewarm: Option<PrewarmAudio> = None;
    let mut camera = CameraTasks::default();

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
        let prewarm_deadline = prewarm.as_ref().and_then(|warm| warm.deadline);
        let has_keyframe_task = camera.keyframe.is_some();
        let has_camera_start = camera.starting.is_some();
        let has_attach = attaching.is_some();
        let has_audio_switch = audio_switch.is_some();
        let should_tick_media = active_media
            .as_ref()
            .is_some_and(|state| !state.local_media_stopped);

        tokio::select! {
            _ = cancel.cancelled() => {
                break None;
            }
            req = requests.recv() => {
                let Some(req) = req else {
                    break None;
                };
                match req {
                    ActorRequest::Command { command, prewarm_devices, reply } => {
                        let req_id = command.request_id().to_owned();
                        pending.retain(|_, command| !command.reply.is_closed());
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

                        let ending_call = match &command {
                            CallCommand::Cancel { call_id, .. }
                            | CallCommand::Hangup { call_id, .. }
                            | CallCommand::Reject { call_id, .. } => Some(call_id),
                            _ => None,
                        };
                        if let Some(call_id) = ending_call {
                            if prewarm.as_ref().is_some_and(|warm| warm.call_id.as_ref().is_none_or(|id| id == call_id)) {
                                PrewarmAudio::stop(prewarm.take());
                            }
                            if attaching.as_ref().is_some_and(|task| task.request.call_id == *call_id) {
                                cancel_attach(&mut attaching, Ok(()));
                            }
                            // Stop granting new device access for the call being cancelled or rejected.
                            if active_media.as_ref().is_none_or(|state| state.call_id != *call_id) {
                                owner_tokens.remove(call_id);
                                for waiter in pending.values_mut() {
                                    waiter.can_acquire_media = false;
                                }
                            }
                        }

                        let can_acquire_media = prewarm_devices.is_some();
                        if let Some(devices) = prewarm_devices.filter(|_| active_media.is_none() && attaching.is_none()) {
                            let opts = audio_options(&devices);
                            let call_id = match &command {
                                CallCommand::Answer { call_id, .. } => Some(call_id.clone()),
                                _ => None,
                            };
                            let deadline = Some(tokio::time::Instant::now() + COMMAND_TIMEOUT);
                            if let Some(warm) = prewarm.as_mut().filter(|warm| warm.opts == opts) {
                                warm.request_id.clone_from(&req_id);
                                warm.call_id = call_id;
                                warm.deadline = deadline;
                            } else {
                                PrewarmAudio::stop(prewarm.take());
                                prewarm = Some(PrewarmAudio {
                                    request_id: req_id.clone(),
                                    call_id,
                                    deadline,
                                    audio: WarmAudio::Opening(spawn_audio_open(opts.clone())),
                                    opts,
                                });
                            }
                        }
                        let sent = tokio::select! {
                            _ = cancel.cancelled() => break None,
                            result = timeout(COMMAND_TIMEOUT, send_json(&mut control.socket, &command)) => result,
                        };
                        let send_error = match sent {
                            Ok(Ok(())) => None,
                            Ok(Err(error)) => Some(error.to_string()),
                            Err(_) => Some("outcome_unknown".into()),
                        };
                        if let Some(error) = send_error {
                            let _ = reply.send(Err(error));
                            break Some("closed".to_string());
                        }
                        pending.insert(req_id, PendingCommand { reply, can_acquire_media });
                    }
                    ActorRequest::AttachMedia(request) => {
                        if request.reply.is_closed() {
                            continue;
                        }
                        let call_id = &request.call_id;
                        if active_media.as_ref().is_some_and(|state| state.call_id == *call_id) {
                            let _ = request.reply.send(Ok(()));
                            continue;
                        }
                        if let Some(task) = attaching.as_mut().filter(|task| task.request.call_id == *call_id) {
                            task.additional_replies.retain(|reply| !reply.is_closed());
                            if task.additional_replies.len() < 64 {
                                task.additional_replies.push(request.reply);
                            } else {
                                let _ = request.reply.send(Err("too_many_pending_commands".into()));
                            }
                            continue;
                        }
                        // A token alone is not permission to reopen devices after a stale IPC.
                        let owned_connected_call = control.call.as_ref().is_some_and(|call| {
                            call.call_id == *call_id
                                && call.owned_by_this_client
                                && call.state == CallState::Connected
                                && call.call_type == request.call_type
                        });
                        let Some(owner_token) = owner_tokens.get(call_id).filter(|_| owned_connected_call).cloned() else {
                            if prewarm.as_ref().is_some_and(|warm| warm.call_id.as_ref() == Some(call_id)) {
                                PrewarmAudio::stop(prewarm.take());
                            }
                            let _ = channel.send(DesktopCallPacket::MediaError {
                                code: "media_attach_failed".into(),
                                message: Some("missing_owner_token".into()),
                            });
                            let _ = request.reply.send(Err("missing_owner_token".into()));
                            continue;
                        };
                        let audio_format = AudioFormat::new(
                            control.format.sample_rate,
                            control.format.channels,
                            control.format.frame_ms,
                        );
                        let Ok(audio_format) = audio_format else {
                            PrewarmAudio::stop(prewarm.take());
                            let _ = channel.send(DesktopCallPacket::MediaError {
                                code: "unsupported".into(),
                                message: audio_format.err().map(|error| error.to_string()),
                            });
                            let _ = request.reply.send(Err("unsupported".into()));
                            continue;
                        };
                        camera.stop(active_media.as_mut());
                        audio_switch = None;
                        if let Some(old) = active_media.take() {
                            old.close().await;
                        }
                        let opts = audio_options(&request.devices);
                        let warm = PrewarmAudio::take_matching(&mut prewarm, call_id, &opts);
                        let endpoint = endpoint.clone();
                        let client_id = control.client_id.clone();
                        let control_format = control.format;
                        let call_id = call_id.clone();
                        let cancelled = cancel.clone();
                        let handle = AbortOnDropHandle::new(tokio::spawn(async move {
                            tokio::select! {
                                _ = cancelled.cancelled() => anyhow::bail!("closed"),
                                result = timeout(ATTACH_TIMEOUT, async {
                                    // A device failure is non-fatal (receive-only media still works).
                                    // A socket failure stops acquisition immediately.
                                    tokio::try_join!(
                                        MediaClient::attach_passthrough_parts(
                                            &endpoint, &client_id, control_format, &call_id, &owner_token,
                                        ),
                                        async { Ok(acquire_audio(warm, opts).await) },
                                    )
                                }) => result.context("media attachment timed out")?,
                            }
                        }));
                        attaching = Some(PendingAttachTask {
                            request, audio_format, handle, switch: None, additional_replies: Vec::new(),
                            pending_track_events: VecDeque::new(),
                        });
                    }
                    ActorRequest::SetLocalMute { muted } => {
                        if let Some(task) = attaching.as_mut() {
                            task.request.initial_muted = muted;
                        }
                        if let Some(state) = active_media.as_mut() {
                            state.muted = muted;
                            if muted {
                                state.mic_level.reset();
                            }
                        }
                    }
                    ActorRequest::SetSpeakerMuted { muted } => {
                        if let Some(task) = attaching.as_mut() {
                            task.request.speaker_muted = muted;
                        }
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
                        }
                    }
                    ActorRequest::SetLocalCamera { enabled, reply } => {
                        if let Some(state) = active_media.as_mut() {
                            state.camera_enabled = enabled && state.call_type == CallType::Video;
                            camera.start(state, ffmpeg.clone(), false, Some(reply));
                        } else {
                            if let Some(task) = attaching.as_mut() {
                                task.request.initial_camera_enabled = enabled;
                            }
                            let _ = reply.send(Ok(()));
                        }
                    }
                    ActorRequest::SwitchDevices { selection, reply } => {
                        if let Some(state) = active_media.as_mut() {
                            switch_media_devices(state, selection, reply, &mut audio_switch, &mut camera, ffmpeg.clone());
                        } else if let Some(task) = attaching.as_mut() {
                            if let Some((_, old)) = task.switch.replace((selection, reply)) {
                                let _ = old.send(Err("superseded".into()));
                            }
                        } else {
                            let _ = reply.send(Ok(()));
                        }
                    }
                    ActorRequest::StopLocalMedia | ActorRequest::StopMedia => {
                        PrewarmAudio::stop(prewarm.take());
                        cancel_attach(&mut attaching, Ok(()));
                        audio_switch = None;
                        owner_tokens.clear();
                        for waiter in pending.values_mut() {
                            waiter.can_acquire_media = false;
                        }
                        camera.stop(active_media.as_mut());
                        if let Some(state) = active_media.as_mut() {
                            state.stop_local_audio();
                        }
                        if matches!(req, ActorRequest::StopMedia) {
                            if let Some(old) = active_media.take() {
                                old.close().await;
                            }
                        }
                    }
                    ActorRequest::VideoFrameAck => {
                        if let Some(state) = active_media.as_mut() {
                            state.reset_video_ack();
                            state.flush_video_frames(&channel, video_channel.as_ref());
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
                            let accepted = *status != CallCommandStatus::Error;
                            let can_acquire_media = waiter.as_ref().is_some_and(|waiter| {
                                waiter.can_acquire_media && !waiter.reply.is_closed()
                            });
                            if accepted && can_acquire_media {
                                if let (Some(cid), Some(token)) = (call_id.as_ref(), owner_token.as_ref()) {
                                    owner_tokens.insert(cid.clone(), token.clone());
                                }
                            }
                            if let Some(warm) = prewarm.as_mut().filter(|warm| warm.request_id == *request_id) {
                                if accepted && can_acquire_media && call_id.is_some() && owner_token.is_some() {
                                    warm.call_id.clone_from(call_id);
                                    warm.deadline = None;
                                } else {
                                    PrewarmAudio::stop(prewarm.take());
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
                        // Teardown is authoritative here, even if the WebView is throttled.
                        match &event {
                            CallEvent::State { call } if !call.owned_by_this_client
                                || matches!(call.state, CallState::Ending | CallState::Ended | CallState::Uncertain) =>
                            {
                                PrewarmAudio::stop(prewarm.take());
                                owner_tokens.remove(&call.call_id);
                                if attaching.as_ref().is_some_and(|task| task.request.call_id == call.call_id) {
                                    cancel_attach(&mut attaching, Ok(()));
                                }
                                if let Some(state) = active_media.as_mut().filter(|state| state.call_id == call.call_id) {
                                    audio_switch = None;
                                    camera.stop(Some(state));
                                    state.stop_local_audio();
                                    if !call.owned_by_this_client || call.state != CallState::Ending {
                                        if let Some(old) = active_media.take() {
                                            old.close().await;
                                        }
                                    }
                                }
                            }
                            CallEvent::Availability { availability }
                                if !availability.busy || !availability.owned_by_this_client =>
                            {
                                PrewarmAudio::stop(prewarm.take());
                                owner_tokens.clear();
                                cancel_attach(&mut attaching, Ok(()));
                                audio_switch = None;
                                camera.stop(active_media.as_mut());
                                if let Some(old) = active_media.take() {
                                    old.close().await;
                                }
                            }
                            _ => {}
                        }
                        if let Some(state) = active_media.as_mut() {
                            let call_id = state.call_id.clone();
                            if let Some(track_id) = apply_receive_event(
                                &mut state.media.receive, &mut state.media.receive_video,
                                &call_id, &event, &channel,
                            ) {
                                state.track_levels.remove(&track_id);
                            }
                            if let CallEvent::State { call } = &event {
                                if call.call_id == call_id {
                                    let _ = state.media.receive.roster(call);
                                    state.media.receive_video.roster(call);
                                }
                            }
                            if let Ok((_, video_send_changed)) = state.media.synchronize_tracks(&control, &call_id) {
                                if video_send_changed {
                                    camera.start(state, ffmpeg.clone(), false, None);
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
                        debug_call("desktop-control", format_args!("control socket closed: {error:#}"));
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
                                            state.flush_video_frames(&channel, video_channel.as_ref());
                                        }
                                    }
                                    MediaPayloadKind::H265AnnexB | MediaPayloadKind::H264AnnexB => {}
                                },
                                Err(error) => {
                                    debug_call("desktop-media", format_args!("dropped malformed media frame: {error:#}"));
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
                                    if camera.keyframe.is_none() {
                                        if let Some(state) = active_media.as_mut().filter(|s| {
                                            !s.local_media_stopped && s.camera_enabled
                                        }) {
                                            if let Some(mut capture) = state.local_video.take() {
                                                let target_call_id = state.call_id.clone();
                                                let target_video_gen = state.video_gen;
                                                let handle = tokio::task::spawn_blocking(move || {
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
                        debug_call("desktop-media", format_args!("media socket closed: {error:#}"));
                        audio_switch = None;
                        camera.stop(active_media.as_mut());
                        if let Some(old) = active_media.take() {
                            old.close().await;
                        }
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "media_closed".into(),
                            message: Some(error.to_string()),
                        });
                    }
                }
            }
            _ = audio_tick.tick(), if should_tick_media => {
                let mut media_write_failed: Option<String> = None;
                if let Some(state) = active_media.as_mut() {
                    let frame_samples = state.audio_format.samples_per_frame();
                    if let Some(audio) = state.local_audio.as_mut() {
                        match audio.frame(frame_samples, state.muted) {
                            Ok(samples) => {
                                if !state.muted {
                                    state.mic_level.observe_i16(&samples);
                                }
                                if let Err(error) = state.media.send_pcm(&samples, state.audio_format).await {
                                    debug_call("desktop-media", format_args!("pcm send failed: {error:#}"));
                                    media_write_failed = Some(error.to_string());
                                }
                            }
                            Err(error) => {
                                let _ = channel.send(DesktopCallPacket::MediaError {
                                    code: "microphone_unavailable".into(),
                                    message: Some(error.to_string()),
                                });
                                stop_audio_handle(state.local_audio.take());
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
                                .and_then(LocalVideoCapture::try_recv);
                            let Some(frame) = next_frame else {
                                break;
                            };
                            if let Err(error) = state.media.send_video(&frame).await {
                                debug_call("desktop-media", format_args!("video send failed: {error:#}"));
                                media_write_failed = Some(error.to_string());
                                break;
                            }
                            if frame.codec == CallVideoCodec::Jpeg {
                                state.pending_local_jpeg = Some(frame.bytes);
                            } else if let Some(decoder) = state.self_view.as_mut() {
                                decoder.feed(&frame);
                            }
                        }
                        if media_write_failed.is_none() {
                            let self_view = match state.local_video.as_ref() {
                                Some(capture) if capture.has_native_self_view() => capture.try_recv_self_view(),
                                _ => state.self_view.as_mut().and_then(SelfViewDecoder::drain_latest),
                            };
                            if let Some(jpeg) = self_view {
                                state.pending_local_jpeg = Some(jpeg);
                            }
                            state.flush_video_frames(&channel, video_channel.as_ref());
                        }
                    }
                }
                if let Some(message) = media_write_failed {
                    audio_switch = None;
                    camera.stop(active_media.as_mut());
                    if let Some(old) = active_media.take() {
                        old.close().await;
                    }
                    let _ = channel.send(DesktopCallPacket::MediaError {
                        code: "media_closed".into(),
                        message: Some(message),
                    });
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
                PrewarmAudio::stop(prewarm.take());
            }
            opened = async {
                match prewarm.as_mut().map(|warm| &mut warm.audio) {
                    Some(WarmAudio::Opening(task)) => task.await,
                    _ => std::future::pending().await,
                }
            } => {
                match opened {
                    Ok(Ok(audio)) if active_media.is_none() => {
                        if let Some(warm) = prewarm.as_mut() {
                            warm.audio = WarmAudio::Ready(audio);
                        }
                    }
                    Ok(Ok(audio)) => {
                        stop_audio_handle(Some(audio));
                        PrewarmAudio::stop(prewarm.take());
                    }
                    _ => {
                        // Attach retries cold if warm-up could not acquire a device.
                        PrewarmAudio::stop(prewarm.take());
                    }
                }
            }
            result = async {
                match attaching.as_mut() {
                    Some(task) => (&mut task.handle).await,
                    None => std::future::pending().await,
                }
            }, if has_attach => {
                let Some(task) = attaching.take() else { continue; };
                let AttachMediaRequest {
                    call_id, call_type, initial_muted, initial_camera_enabled, devices, speaker_muted, reply,
                } = *task.request;
                if reply.is_closed() && task.additional_replies.iter().all(|reply| reply.is_closed()) {
                    if let Ok(Ok((_, Ok(audio)))) = result {
                        stop_audio_handle(Some(audio));
                    }
                    continue;
                }
                let replies = std::iter::once(reply).chain(task.additional_replies);
                let (mut media, local_audio) = match result.context("media attach task failed").and_then(|result| result) {
                    Ok(parts) => parts,
                    Err(error) => {
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "media_attach_failed".into(),
                            message: Some(error.to_string()),
                        });
                        for reply in replies {
                            let _ = reply.send(Err("media_attach_failed".into()));
                        }
                        continue;
                    }
                };
                let _ = media.synchronize_tracks(&control, &call_id);
                replay_pending_track_events(
                    task.pending_track_events, &mut media.receive, &mut media.receive_video,
                    &call_id, &channel,
                );
                if let Some(call) = control.call.as_ref().filter(|call| call.call_id == call_id) {
                    let _ = media.receive.roster(call);
                    media.receive_video.roster(call);
                }
                let _ = channel.send(DesktopCallPacket::TracksSynced { tracks: all_media_tracks(&media) });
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
                    active_video_format: None,
                    self_view: None,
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
                    video_in_flight: 0,
                    video_in_flight_since: None,
                });
                for reply in replies {
                    let _ = reply.send(Ok(()));
                }
                if let Some((selection, reply)) = task.switch {
                    switch_media_devices(state, selection, reply, &mut audio_switch, &mut camera, ffmpeg.clone());
                }
                camera.start(state, ffmpeg.clone(), false, None);
            }
            result = async {
                match audio_switch.as_mut() {
                    Some(task) => (&mut task.handle).await,
                    None => std::future::pending().await,
                }
            }, if has_audio_switch => {
                let Some(task) = audio_switch.take() else { continue; };
                let result = match result.context("audio switch task failed").and_then(|result| result) {
                    Ok(mut audio) => {
                        if let Some(state) = active_media.as_mut().filter(|state| !state.local_media_stopped) {
                            audio.discard_capture();
                            stop_audio_handle(state.local_audio.replace(audio));
                        } else {
                            stop_audio_handle(Some(audio));
                        }
                        Ok(())
                    }
                    Err(error) => {
                        if let Some(state) = active_media.as_mut() {
                            // Keep using the old session and allow another attempt at the selection.
                            let old = state.local_audio.as_ref().map(|audio| &audio.options);
                            state.devices.input_device_id = old.and_then(|opts| opts.input_device.clone());
                            state.devices.output_device_id = old.and_then(|opts| opts.output_device.clone());
                        }
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "microphone_unavailable".into(),
                            message: Some(error.to_string()),
                        });
                        Err("microphone_unavailable".into())
                    }
                };
                let _ = task.reply.send(result);
            }
            result = async {
                match camera.starting.as_mut() {
                    Some(task) => (&mut task.handle).await,
                    None => std::future::pending().await,
                }
            }, if has_camera_start => {
                let Some(task) = camera.starting.take() else { continue; };
                let result = match result.context("camera startup task failed").and_then(|result| result) {
                    Ok((capture, self_view)) => {
                        if let Some(state) = active_media.as_mut().filter(|state| {
                            state.call_id == task.call_id && state.video_gen == task.video_gen
                                && !state.local_media_stopped && state.camera_enabled && state.video_track_is_active()
                        }) {
                            state.local_video = Some(capture);
                            state.self_view = self_view;
                            state.active_video_format = Some(task.format);
                            Ok(())
                        } else {
                            tokio::spawn(stop_video_handles(Some(capture), self_view));
                            Err("superseded".into())
                        }
                    }
                    Err(error) => {
                        let _ = channel.send(DesktopCallPacket::MediaError {
                            code: "camera_unavailable".into(),
                            message: Some(error.to_string()),
                        });
                        Err("camera_unavailable".into())
                    }
                };
                for reply in task.replies {
                    let _ = reply.send(result.clone());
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
                            tokio::spawn(stop_video_handles(Some(capture), None));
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

    PrewarmAudio::stop(prewarm.take());
    cancel_attach(&mut attaching, disconnect_code.clone().map_or(Ok(()), Err));
    drop(audio_switch);
    camera.stop(active_media.as_mut());
    if let Some(old) = active_media.take() {
        old.close().await;
    }
    if let Some(retiring) = camera.retiring.take() {
        let _ = timeout(TEARDOWN_TIMEOUT, retiring).await;
    }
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
    webview: Webview,
) -> Result<CallConnectResponse, String> {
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
            CallChannels {
                events: channel,
                video: video_channel.map(|id| id.channel_on(webview)),
            },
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
    webview: Webview,
) -> Result<u64, String> {
    let _ = validate_camera_id_syntax(camera_id.as_deref())?;
    let ffmpeg = resolve_ffmpeg(&state.binaries);
    let gen = state.calls.preview_gen.fetch_add(1, Ordering::AcqRel) + 1;
    let mut preview = state.calls.preview.lock().await;
    preview.stop_if(|current| current < gen).await;
    if state.calls.preview_gen.load(Ordering::Acquire) != gen {
        return Err("preview_superseded".into());
    }

    // Register startup as part of the session, so stopping can wait for FFmpeg
    // even if a call connects before the preview has returned its generation.
    let (ready, started) = oneshot::channel();
    let cancel = state.calls.root_cancel.child_token();
    let loop_cancel = cancel.clone();
    let startup_cancel = cancel.clone();
    let video_channel: Option<VideoChannel> = video_channel.map(|id| id.channel_on(webview));
    let task = tauri::async_runtime::spawn(async move {
        let capture = tokio::task::spawn_blocking(move || -> Result<LocalVideoCapture, String> {
            if startup_cancel.is_cancelled() {
                return Err("preview_superseded".into());
            }
            let source = resolve_verified_camera_source(camera_id.as_deref(), ffmpeg.as_deref())?;
            if startup_cancel.is_cancelled() {
                return Err("preview_superseded".into());
            }
            LocalVideoCapture::start_preview(&source, 480, 360, 24, ffmpeg.as_deref())
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|_| "Camera preview task failed".to_string())
        .and_then(|result| result);
        let mut capture = match capture {
            Ok(capture) => capture,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        if loop_cancel.is_cancelled() || ready.send(Ok(())).is_err() {
            stop_video_handles(Some(capture), None).await;
            return;
        }
        loop {
            tokio::select! {
                _ = loop_cancel.cancelled() => break,
                frame = capture.recv_latest() => {
                    let Some(frame) = frame else { break };
                    let sent = if let Some(video) = &video_channel {
                        video.send(InvokeResponseBody::Raw(frame.bytes))
                    } else {
                        channel.send(DesktopPreviewPacket::Frame {
                            jpeg: STANDARD.encode(&frame.bytes),
                        })
                    };
                    if sent.is_err() {
                        break;
                    }
                }
            }
        }
        stop_video_handles(Some(capture), None).await;
        let _ = channel.send(DesktopPreviewPacket::Ended);
    });

    preview.current = Some(PreviewSession {
        generation: gen,
        cancel,
        task,
    });
    drop(preview);
    let result = started.await;
    if state.calls.preview_gen.load(Ordering::Acquire) != gen {
        return Err("preview_superseded".into());
    }
    result.map_err(|_| "Camera preview task failed".to_string())??;
    Ok(gen)
}

#[tauri::command]
pub async fn call_preview_stop(
    state: State<'_, Desktop>,
    generation: Option<u64>,
) -> Result<(), String> {
    state.calls.stop_preview_if(generation).await;
    Ok(())
}

async fn start_call_command(
    manager: &CallManager,
    tx: &mpsc::UnboundedSender<ActorRequest>,
    command: CallCommand,
    devices: Option<DeviceSelection>,
) -> Result<OwnerResult, String> {
    // Missing IPC devices default to the OS inputs/outputs, including for an older WebView.
    let devices = devices.unwrap_or_default();
    validate_camera_id_syntax(devices.camera_device_id.as_deref())?;
    let (_, result) = tokio::join!(
        manager.stop_preview(),
        send_actor_command_with_devices(tx, command, Some(devices)),
    );
    result
}

#[tauri::command]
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
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let result = start_call_command(
        &state.calls,
        &tx,
        CallCommand::Dial {
            request_id,
            target: CallTarget::Direct { contact_id },
            call_type: options.call_type,
            camera_enabled: options.camera_enabled,
            muted: options.muted,
        },
        devices,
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
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let result = start_call_command(
        &state.calls,
        &tx,
        CallCommand::Dial {
            request_id,
            target: CallTarget::Conference { group_id, invitees },
            call_type: options.call_type,
            camera_enabled: options.camera_enabled,
            muted: options.muted,
        },
        devices,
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
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    let result = start_call_command(
        &state.calls,
        &tx,
        CallCommand::Join {
            request_id,
            invitation_id,
            invitation_revision,
            camera_enabled: options.camera_enabled,
            muted: options.muted,
        },
        devices,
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
    let tx = state.calls.sender(&connection_id, &account_id).await?;
    start_call_command(
        &state.calls,
        &tx,
        CallCommand::Answer {
            request_id,
            call_id,
            expected_revision,
            camera_enabled: options.camera_enabled,
            muted: options.muted,
        },
        devices,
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
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    if let Ok(tx) = state.calls.sender(&connection_id, &account_id).await {
        let _ = tx.send(ActorRequest::StopLocalMedia);
    }
    Ok(())
}

#[tauri::command]
pub async fn call_stop_media(
    state: State<'_, Desktop>,
    connection_id: String,
    account_id: String,
) -> Result<(), String> {
    validate_account_id(&account_id)?;
    if let Ok(tx) = state.calls.sender(&connection_id, &account_id).await {
        let _ = tx.send(ActorRequest::StopMedia);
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
        CallAudioFormat, CallCapabilities, CallDirection, CallKind, CallState, CallTrackDirection,
        CallVideoMode, CallView, CallsAvailability, CALL_PROTOCOL_VERSION,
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
            CallChannels {
                events: channel,
                video: None,
            },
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

    #[tokio::test]
    async fn concurrent_preview_stop_waits_for_teardown_even_if_first_waiter_leaves() {
        let manager = CallManager::default();
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let (finish_teardown, teardown) = oneshot::channel();
        let task = tauri::async_runtime::spawn(async move {
            task_cancel.cancelled().await;
            teardown.await.unwrap();
        });
        manager.preview.lock().await.current = Some(PreviewSession {
            generation: 1,
            cancel: cancel.clone(),
            task,
        });

        let mut first = Box::pin(manager.stop_preview());
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(cancel.is_cancelled());
        let mut concurrent = Box::pin(manager.stop_preview());
        assert!(futures_util::poll!(&mut concurrent).is_pending());
        drop(first);
        assert!(futures_util::poll!(&mut concurrent).is_pending());

        finish_teardown.send(()).unwrap();
        timeout(Duration::from_secs(2), concurrent).await.unwrap();
        assert!(manager.preview.lock().await.retiring.is_none());
    }

    fn pending_attach(reply: MediaReply) -> PendingAttachTask {
        PendingAttachTask {
            request: Box::new(AttachMediaRequest {
                call_id: "call-1".into(),
                call_type: CallType::Video,
                initial_muted: false,
                initial_camera_enabled: false,
                devices: DeviceSelection::default(),
                speaker_muted: false,
                reply,
            }),
            audio_format: AudioFormat::new(16000, 1, 20).unwrap(),
            handle: AbortOnDropHandle::new(tokio::spawn(std::future::pending())),
            switch: None,
            additional_replies: Vec::new(),
            pending_track_events: VecDeque::new(),
        }
    }

    #[tokio::test]
    async fn pending_attach_replays_track_changes_into_receive_state() {
        let (reply, _done) = oneshot::channel();
        let mut task = pending_attach(reply);
        let call_id = task.request.call_id.clone();
        let audio_track = |generation| CallTrack::Audio {
            id: 2,
            generation,
            direction: CallTrackDirection::Receive,
            format: CallAudioFormat::default(),
            participant_id: None,
        };
        let video_track = CallTrack::Video {
            id: 3,
            generation: 1,
            direction: CallTrackDirection::Receive,
            format: CallVideoFormat {
                codec: CallVideoCodec::Jpeg,
                mode: CallVideoMode::Transcoded,
                max_width: 320,
                max_height: 240,
                max_fps: 24,
                bitrate_kbps: None,
            },
            participant_id: None,
            active: true,
        };
        for event in [
            CallEvent::TrackAdded {
                call_id: call_id.clone(),
                track: audio_track(1),
            },
            CallEvent::TrackAdded {
                call_id: call_id.clone(),
                track: video_track,
            },
            CallEvent::TrackUpdated {
                call_id: call_id.clone(),
                track: audio_track(2),
            },
            CallEvent::TrackRemoved {
                call_id: "other-call".into(),
                track_id: 2,
                generation: 2,
                reason: "source_unavailable".into(),
            },
            CallEvent::TrackRemoved {
                call_id: call_id.clone(),
                track_id: 3,
                generation: 1,
                reason: "source_unavailable".into(),
            },
        ] {
            assert!(!task.handle.is_finished());
            task.buffer_track_event(&event);
        }
        assert_eq!(task.pending_track_events.len(), 4);

        // Replay into the empty receive snapshot from media.ready.
        let mut audio = ReceiveAudio::new(task.audio_format, vec![]).unwrap();
        let mut video = ReceiveVideo::new_passthrough(vec![]);
        let (send_packet, mut packets) = mpsc::unbounded_channel();
        let channel = Channel::new(move |body| {
            let InvokeResponseBody::Json(text) = body else {
                panic!("expected JSON")
            };
            send_packet
                .send(serde_json::from_str::<Value>(&text).unwrap())
                .unwrap();
            Ok(())
        });
        replay_pending_track_events(
            task.pending_track_events,
            &mut audio,
            &mut video,
            &call_id,
            &channel,
        );
        assert_eq!(audio.tracks().collect::<Vec<_>>(), [&audio_track(2)]);
        assert!(video.tracks().is_empty());
        let packet = packets.try_recv().unwrap();
        assert_eq!(packet["type"], "trackCleared");
        assert_eq!(packet["trackId"], 3);
        assert!(packets.try_recv().is_err());
    }

    #[tokio::test]
    async fn cancelling_pending_attach_resolves_all_replies() {
        let (reply, original) = oneshot::channel();
        let (reply_additional, additional) = oneshot::channel();
        let (reply_switch, switch) = oneshot::channel();
        let mut task = pending_attach(reply);
        task.additional_replies.push(reply_additional);
        task.switch = Some((DeviceSelection::default(), reply_switch));
        let mut attaching = Some(task);

        cancel_attach(&mut attaching, Ok(()));

        assert!(attaching.is_none());
        for reply in [original, additional, switch] {
            assert_eq!(reply.await, Ok(Ok(())));
        }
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
    fn video_batch_pacing_gates_while_in_flight_until_ack_or_timeout() {
        let t0 = Instant::now();
        assert!(can_dispatch_video_batch(0, None, t0));
        assert!(can_dispatch_video_batch(
            1,
            Some(t0),
            t0 + Duration::from_millis(40)
        ));
        assert!(!can_dispatch_video_batch(
            2,
            Some(t0),
            t0 + Duration::from_millis(79)
        ));
        assert!(can_dispatch_video_batch(
            2,
            Some(t0),
            t0 + VIDEO_ACK_TIMEOUT
        ));
    }

    #[tokio::test]
    async fn prewarm_handoff_reuses_matching_task_and_aborts_mismatches() {
        fn pending_audio(
            opts: AudioDeviceOptions,
        ) -> (Option<PrewarmAudio>, oneshot::Receiver<()>) {
            // The sender is dropped when the fake open is cancelled. No real device is opened.
            let (on_abort, aborted) = oneshot::channel();
            let handle = AbortOnDropHandle::new(tokio::spawn(async move {
                let _on_abort = on_abort;
                std::future::pending().await
            }));
            (
                Some(PrewarmAudio {
                    request_id: "request".into(),
                    call_id: Some("call-1".into()),
                    deadline: None,
                    opts,
                    audio: WarmAudio::Opening(handle),
                }),
                aborted,
            )
        }

        let opts = AudioDeviceOptions::default();
        let (mut warm, mut aborted) = pending_audio(opts.clone());
        let handoff = PrewarmAudio::take_matching(&mut warm, "call-1", &opts);
        assert!(matches!(handoff, Some(WarmAudio::Opening(_))));
        assert!(warm.is_none());
        assert_eq!(aborted.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        drop(handoff);
        assert!(timeout(Duration::from_secs(1), aborted)
            .await
            .unwrap()
            .is_err());

        let (mut warm, aborted) = pending_audio(opts.clone());
        assert!(PrewarmAudio::take_matching(&mut warm, "other-call", &opts).is_none());
        assert!(timeout(Duration::from_secs(1), aborted)
            .await
            .unwrap()
            .is_err());

        let (mut warm, aborted) = pending_audio(opts);
        let other_device = AudioDeviceOptions {
            input_device: Some("different-mic".into()),
            ..AudioDeviceOptions::default()
        };
        assert!(PrewarmAudio::take_matching(&mut warm, "call-1", &other_device).is_none());
        assert!(timeout(Duration::from_secs(1), aborted)
            .await
            .unwrap()
            .is_err());
    }

    #[test]
    fn raw_remote_video_packet_uses_little_endian_and_a_utf8_byte_count() {
        let frame = RawVideoFrame {
            track_id: 0x1234_5678,
            generation: 1,
            participant_id: Some("李".into()),
            rotation_degrees: 270,
            jpeg: vec![0xff, 0xd8, 0xff, 0xd9],
        };
        assert_eq!(
            encode_remote_video_packet(&frame).unwrap(),
            [1, 3, 0x78, 0x56, 0x34, 0x12, 3, 0, 0xe6, 0x9d, 0x8e, 0xff, 0xd8, 0xff, 0xd9]
        );
    }
}
