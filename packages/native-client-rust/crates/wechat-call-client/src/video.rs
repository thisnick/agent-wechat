//! Shared local camera enumeration, FFmpeg capture/encoding, and remote video
//! track reception for both `wx calls` CLI and the desktop Tauri client.
//!
//! No camera device is ever opened during enumeration, monitoring, or while the
//! camera is turned off.

#[cfg(target_os = "macos")]
mod videotoolbox;
mod y4m;

use crate::transport::debug_call;
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, Notify};
use wechat_call_contracts::{
    call_types::{
        CallControl, CallEvent, CallTrack, CallTrackDirection, CallVideoCapabilities,
        CallVideoCodec, CallVideoFormat, CallVideoMode, CallView,
    },
    pcm_envelope::{
        MediaPayloadKind, WireMediaFrame, FLAG_CODEC_CONFIG, FLAG_KEYFRAME, FLAG_ROTATE_90,
        MAX_VIDEO_PAYLOAD_BYTES,
    },
};
use wechat_calls::avi_frames::{AviFrame, AviFrameReader};
use y4m::Y4mReader;

const FFMPEG_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_CAPTURE_BUFFER_BYTES: usize = MAX_VIDEO_PAYLOAD_BYTES * 2;
const MAX_CAPTURE_STDERR_BYTES: usize = 4096;
/// About three seconds of video.
const MAX_UNANSWERED_PICTURES: u32 = 45;
const MAX_DECODE_DIMENSION: u32 = 2048;
const MAX_DECODE_ALLOC_BYTES: u64 = 16 * 1024 * 1024;

/// A discovered local camera device (metadata only; never opened during listing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Probed local FFmpeg video codec availability.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FfmpegVideoCapabilities {
    pub ffmpeg_path: Option<PathBuf>,
    pub h265_encode: bool,
    pub h264_encode: bool,
    /// Whether FFmpeg exposes the macOS VideoToolbox HEVC encoder.
    pub hevc_videotoolbox: bool,
    /// Whether FFmpeg exposes the macOS VideoToolbox H.264 encoder.
    pub h264_videotoolbox: bool,
    pub jpeg_encode: bool,
    /// Whether FFmpeg has the `-fps_mode` option, which replaced `-vsync` in 5.1.
    pub fps_mode: bool,
}

/// Locate the `ffmpeg` binary via explicit override, `WX_FFMPEG_BIN`, or `PATH`.
pub fn find_ffmpeg(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(explicit) = override_path {
        if explicit.is_file() {
            return Some(explicit.to_path_buf());
        }
    }
    if let Ok(explicit) = std::env::var("WX_FFMPEG_BIN") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let bin_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    #[cfg(not(windows))]
    for fallback in [
        "/usr/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/opt/homebrew/bin/ffmpeg",
    ] {
        let path = PathBuf::from(fallback);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Probe and cache FFmpeg encoder capabilities for the resolved binary.
pub fn probe_ffmpeg_capabilities(override_path: Option<&Path>) -> FfmpegVideoCapabilities {
    static CACHED: OnceLock<Mutex<BTreeMap<Option<PathBuf>, FfmpegVideoCapabilities>>> =
        OnceLock::new();
    let resolved = find_ffmpeg(override_path);
    let cache = CACHED.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(caps) = guard.get(&resolved) {
            return caps.clone();
        }
    }
    let probed = match &resolved {
        Some(ffmpeg) => {
            let encoders = run_ffmpeg_text(ffmpeg, &["-hide_banner", "-encoders"]);
            FfmpegVideoCapabilities {
                ffmpeg_path: Some(ffmpeg.clone()),
                h265_encode: has_codec(&encoders, "libx265"),
                h264_encode: has_codec(&encoders, "libx264"),
                hevc_videotoolbox: has_codec(&encoders, "hevc_videotoolbox"),
                h264_videotoolbox: has_codec(&encoders, "h264_videotoolbox"),
                jpeg_encode: has_codec(&encoders, "mjpeg"),
                fps_mode: run_ffmpeg_text(ffmpeg, &["-hide_banner", "-h", "long"])
                    .lines()
                    .any(|line| line.starts_with("-fps_mode")),
            }
        }
        None => FfmpegVideoCapabilities::default(),
    };
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 8 {
            guard.clear();
        }
        guard.insert(resolved, probed.clone());
    }
    probed
}

fn run_ffmpeg_text(ffmpeg: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let Ok(mut child) = cmd.spawn() else {
        return String::new();
    };
    let read_capped = |stream: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut out = Vec::new();
            if let Some(reader) = stream {
                let _ = reader.take(256 * 1024).read_to_end(&mut out);
            }
            out
        })
    };
    let stdout_handle = read_capped(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let stderr_handle = read_capped(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + FFMPEG_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    let mut combined = String::from_utf8_lossy(&stdout).into_owned();
    if !stderr.is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(&String::from_utf8_lossy(&stderr));
    }
    combined
}

fn has_codec(listing: &str, name: &str) -> bool {
    listing.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let _flags = parts.next();
        parts.next() == Some(name)
    })
}

/// Configured camera source for outgoing video calls.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CameraSource {
    /// Automatically pick the first available local camera when camera is enabled.
    #[default]
    Auto,
    /// Disable local camera capture.
    Off,
    /// Generate a synthetic animated FFmpeg `testsrc2` pattern (for headless/container testing).
    Test,
    /// Generate FFmpeg `smptebars` color bars (for headless/container testing).
    Smpte,
    /// Generate a solid color frame via FFmpeg `color=c=...` (for headless/container testing).
    Color(String),
    /// Loop a local video or image file via FFmpeg.
    File(PathBuf),
    /// Use an explicit camera device path or platform capture name/index.
    Device(String),
}

impl CameraSource {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        ensure!(
            !trimmed.is_empty() && !trimmed.chars().any(char::is_control),
            "invalid camera source"
        );
        if trimmed.eq_ignore_ascii_case("auto") {
            return Ok(Self::Auto);
        }
        if trimmed.eq_ignore_ascii_case("off") || trimmed.eq_ignore_ascii_case("none") {
            return Ok(Self::Off);
        }
        if trimmed.eq_ignore_ascii_case("test") {
            return Ok(Self::Test);
        }
        if trimmed.eq_ignore_ascii_case("smpte") {
            return Ok(Self::Smpte);
        }
        if let Some(color) = trimmed.strip_prefix("color:") {
            let color = color.trim();
            ensure!(
                !color.is_empty()
                    && color.len() <= 32
                    && color
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'#' | b'@' | b'.')),
                "invalid color camera source (use e.g. color:red or color:#00ff00)"
            );
            return Ok(Self::Color(color.to_owned()));
        }
        if let Some(path) = trimmed.strip_prefix("file:") {
            ensure!(!path.trim().is_empty(), "camera file path is required");
            return Ok(Self::File(PathBuf::from(path)));
        }
        ensure!(
            !trimmed.starts_with('-'),
            "camera device name cannot start with '-'"
        );
        #[cfg(target_os = "windows")]
        ensure!(
            !trimmed.contains(':'),
            "camera device name cannot contain ':'"
        );
        Ok(Self::Device(trimmed.to_owned()))
    }

    pub fn label(&self) -> String {
        match self {
            Self::Auto => "auto".into(),
            Self::Off => "off".into(),
            Self::Test => "test".into(),
            Self::Smpte => "smpte".into(),
            Self::Color(spec) => format!("color:{spec}"),
            Self::File(path) => format!("file:{}", path.display()),
            Self::Device(device) => device.clone(),
        }
    }

    pub fn is_off(&self) -> bool {
        matches!(self, Self::Off)
    }
}

/// Enumerate local camera devices without opening or capturing any device.
pub fn list_cameras() -> Vec<CameraDevice> {
    list_cameras_with_ffmpeg(None)
}

type CameraCache = Mutex<BTreeMap<PathBuf, (Instant, Vec<CameraDevice>)>>;
static CAMERAS: OnceLock<CameraCache> = OnceLock::new();
const CAMERA_CACHE_TTL: Duration = Duration::from_secs(15);
const EMPTY_CAMERA_CACHE_TTL: Duration = Duration::from_secs(2);

/// Enumerate local camera devices, reusing a recent list for the resolved FFmpeg binary.
pub fn list_cameras_with_ffmpeg(override_ffmpeg: Option<&Path>) -> Vec<CameraDevice> {
    let resolved = find_ffmpeg(override_ffmpeg);
    if let Some(ffmpeg) = &resolved {
        if let Ok(cache) = CAMERAS.get_or_init(CameraCache::default).lock() {
            if let Some((updated, cameras)) = cache.get(ffmpeg) {
                let ttl = if cameras.is_empty() {
                    EMPTY_CAMERA_CACHE_TTL
                } else {
                    CAMERA_CACHE_TTL
                };
                if updated.elapsed() < ttl {
                    return cameras.clone();
                }
            }
        }
    }
    refresh_cameras(resolved)
}

/// Bypass the camera-list cache and store the result of a fresh enumeration.
pub fn list_cameras_fresh_with_ffmpeg(override_ffmpeg: Option<&Path>) -> Vec<CameraDevice> {
    refresh_cameras(find_ffmpeg(override_ffmpeg))
}

fn refresh_cameras(ffmpeg: Option<PathBuf>) -> Vec<CameraDevice> {
    let cameras = query_cameras(ffmpeg.as_deref());
    if let Some(ffmpeg) = ffmpeg {
        if let Ok(mut cache) = CAMERAS.get_or_init(CameraCache::default).lock() {
            if cache.len() >= 8 && !cache.contains_key(&ffmpeg) {
                if let Some(oldest) = cache.iter().min_by_key(|(_, (updated, _))| *updated) {
                    let oldest = oldest.0.clone();
                    cache.remove(&oldest);
                }
            }
            cache.insert(ffmpeg, (Instant::now(), cameras.clone()));
        }
    }
    cameras
}

fn query_cameras(ffmpeg: Option<&Path>) -> Vec<CameraDevice> {
    #[cfg(target_os = "linux")]
    {
        let _ = ffmpeg;
        list_linux_v4l2_cameras()
    }
    #[cfg(target_os = "macos")]
    {
        let Some(ffmpeg) = ffmpeg else {
            return Vec::new();
        };
        let output = run_ffmpeg_text(
            ffmpeg,
            &[
                "-hide_banner",
                "-f",
                "avfoundation",
                "-list_devices",
                "true",
                "-i",
                "",
            ],
        );
        parse_avfoundation_cameras(&output)
    }
    #[cfg(target_os = "windows")]
    {
        let Some(ffmpeg) = ffmpeg else {
            return Vec::new();
        };
        let output = run_ffmpeg_text(
            ffmpeg,
            &[
                "-hide_banner",
                "-list_devices",
                "true",
                "-f",
                "dshow",
                "-i",
                "dummy",
            ],
        );
        parse_dshow_cameras(&output)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = ffmpeg;
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
fn list_linux_v4l2_cameras() -> Vec<CameraDevice> {
    let Ok(entries) = std::fs::read_dir("/sys/class/video4linux") else {
        return Vec::new();
    };
    let mut nodes: Vec<(u32, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(num_str) = name.strip_prefix("video") else {
            continue;
        };
        let Ok(num) = num_str.parse::<u32>() else {
            continue;
        };
        let dev_path = PathBuf::from("/dev").join(&name);
        if !dev_path.exists() {
            continue;
        }
        let sys_path = entry.path();
        // Linux V4L2 creates secondary metadata nodes (index >= 1) next to each
        // capture node (index == 0). Skip secondary nodes when index is reported.
        if let Ok(index) = std::fs::read_to_string(sys_path.join("index")) {
            if index.trim().parse::<u32>().is_ok_and(|idx| idx != 0) {
                continue;
            }
        }
        let label = std::fs::read_to_string(sys_path.join("name"))
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| format!("Camera {num}"));
        nodes.push((num, label, dev_path));
    }
    nodes.sort_by_key(|(num, _, _)| *num);
    nodes
        .into_iter()
        .enumerate()
        .map(|(idx, (_, name, dev_path))| CameraDevice {
            id: dev_path.display().to_string(),
            name,
            is_default: idx == 0,
        })
        .collect()
}

/// Parse FFmpeg's `avfoundation -list_devices true` output into video camera entries,
/// skipping audio devices and virtual `Capture screen` sources.
pub fn parse_avfoundation_cameras(output: &str) -> Vec<CameraDevice> {
    let mut in_video = false;
    let mut devices = Vec::new();
    for line in output.lines() {
        if line.contains("AVFoundation video devices:") {
            in_video = true;
            continue;
        }
        if line.contains("AVFoundation audio devices:") {
            in_video = false;
            continue;
        }
        if !in_video {
            continue;
        }
        // Format: `[AVFoundation indev @ 0x...] [0] FaceTime HD Camera`
        let Some(after_prefix) = line.split("] [").nth(1) else {
            continue;
        };
        let Some((idx_str, rest)) = after_prefix.split_once(']') else {
            continue;
        };
        if idx_str.trim().parse::<u32>().is_err() {
            continue;
        }
        let name = rest.trim();
        if name.is_empty() || name.to_ascii_lowercase().starts_with("capture screen") {
            continue;
        }
        devices.push(CameraDevice {
            id: idx_str.trim().to_owned(),
            name: name.to_owned(),
            is_default: devices.is_empty(),
        });
    }
    devices
}

/// Parse FFmpeg's Windows `dshow -list_devices true` output into video camera entries.
/// Supports both FFmpeg 5+ inline `"Name" (video)` lines and legacy section headers.
pub fn parse_dshow_cameras(output: &str) -> Vec<CameraDevice> {
    let mut in_legacy_video = false;
    let mut devices = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.contains("DirectShow video devices") {
            in_legacy_video = true;
            continue;
        }
        if trimmed.contains("DirectShow audio devices") {
            in_legacy_video = false;
            continue;
        }
        if trimmed.contains("Alternative name") {
            continue;
        }
        let is_video = if trimmed.ends_with("(video)") {
            true
        } else if trimmed.ends_with("(audio)") || trimmed.ends_with("(none)") {
            false
        } else {
            in_legacy_video
        };
        if !is_video {
            continue;
        }
        let Some(first_quote) = trimmed.find('"') else {
            continue;
        };
        let after_first = &trimmed[first_quote + 1..];
        let Some(second_quote) = after_first.find('"') else {
            continue;
        };
        let name = after_first[..second_quote].trim();
        if name.is_empty() || name.contains(':') {
            continue;
        }
        devices.push(CameraDevice {
            id: name.to_owned(),
            name: name.to_owned(),
            is_default: devices.is_empty(),
        });
    }
    devices
}

/// Compute video capabilities this client should advertise in `call.ready`.
///
/// The client renders received video from standalone JPEG frames and encodes
/// outgoing video via FFmpeg into whichever codec the local FFmpeg installation
/// supports.
pub fn client_video_capabilities(
    daemon_supports_video: bool,
    override_ffmpeg: Option<&Path>,
) -> Option<CallVideoCapabilities> {
    client_video_capabilities_with_receive(daemon_supports_video, override_ffmpeg, None)
}

fn videotoolbox_enabled() -> bool {
    cfg!(target_os = "macos") && std::env::var("WX_CALL_SW_ENCODE").as_deref() != Ok("1")
}

fn codec_cache_key(codec: CallVideoCodec) -> u8 {
    match codec {
        CallVideoCodec::H265 => 1,
        CallVideoCodec::H264 => 2,
        CallVideoCodec::Jpeg => 3,
    }
}

type FailedHardwareSet = Mutex<BTreeSet<(PathBuf, u8)>>;
static FAILED_VIDEOTOOLBOX: OnceLock<FailedHardwareSet> = OnceLock::new();

fn is_videotoolbox_failed(ffmpeg: &Path, codec: CallVideoCodec) -> bool {
    FAILED_VIDEOTOOLBOX
        .get_or_init(FailedHardwareSet::default)
        .lock()
        .is_ok_and(|guard| guard.contains(&(ffmpeg.to_path_buf(), codec_cache_key(codec))))
}

fn mark_videotoolbox_failed(ffmpeg: &Path, codec: CallVideoCodec) {
    if let Ok(mut guard) = FAILED_VIDEOTOOLBOX
        .get_or_init(FailedHardwareSet::default)
        .lock()
    {
        if guard.len() >= 16 {
            guard.clear();
        }
        guard.insert((ffmpeg.to_path_buf(), codec_cache_key(codec)));
    }
}

fn has_software_encoder(caps: &FfmpegVideoCapabilities, codec: CallVideoCodec) -> bool {
    match codec {
        CallVideoCodec::H265 => caps.h265_encode,
        CallVideoCodec::H264 => caps.h264_encode,
        CallVideoCodec::Jpeg => caps.jpeg_encode,
    }
}

fn has_videotoolbox_encoder(caps: &FfmpegVideoCapabilities, codec: CallVideoCodec) -> bool {
    match codec {
        CallVideoCodec::H265 => caps.hevc_videotoolbox,
        CallVideoCodec::H264 => caps.h264_videotoolbox,
        CallVideoCodec::Jpeg => false,
    }
}

fn can_use_videotoolbox(
    ffmpeg: &Path,
    codec: CallVideoCodec,
    caps: &FfmpegVideoCapabilities,
    allow_videotoolbox: bool,
) -> bool {
    allow_videotoolbox
        && has_videotoolbox_encoder(caps, codec)
        && !is_videotoolbox_failed(ffmpeg, codec)
}

fn stderr_suggests_encoder_failure(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("videotoolbox")
        || lower.contains("unrecognized option")
        || lower.contains("unknown option")
        || lower.contains("error initializing output stream")
        || lower.contains("error while opening encoder")
        || lower.contains("failed to create compression session")
}

/// Compute video capabilities this client should advertise in `call.ready`, with
/// an optional receive-codec preference override (defaulting to standalone JPEG).
pub fn client_video_capabilities_with_receive(
    daemon_supports_video: bool,
    override_ffmpeg: Option<&Path>,
    receive_codecs: Option<Vec<CallVideoCodec>>,
) -> Option<CallVideoCapabilities> {
    client_video_capabilities_inner(
        daemon_supports_video,
        override_ffmpeg,
        receive_codecs,
        videotoolbox_enabled(),
    )
}

fn client_video_capabilities_inner(
    daemon_supports_video: bool,
    override_ffmpeg: Option<&Path>,
    receive_codecs: Option<Vec<CallVideoCodec>>,
    allow_videotoolbox: bool,
) -> Option<CallVideoCapabilities> {
    if !daemon_supports_video {
        return None;
    }
    let host = probe_ffmpeg_capabilities(override_ffmpeg);
    let mut send_codecs = Vec::new();
    if let Some(ffmpeg) = host.ffmpeg_path.as_deref() {
        if host.h265_encode
            || can_use_videotoolbox(ffmpeg, CallVideoCodec::H265, &host, allow_videotoolbox)
        {
            send_codecs.push(CallVideoCodec::H265);
        }
        if host.h264_encode
            || can_use_videotoolbox(ffmpeg, CallVideoCodec::H264, &host, allow_videotoolbox)
        {
            send_codecs.push(CallVideoCodec::H264);
        }
        if host.jpeg_encode {
            send_codecs.push(CallVideoCodec::Jpeg);
        }
    }
    let receive_codecs = receive_codecs
        .filter(|list| !list.is_empty())
        .unwrap_or_else(|| vec![CallVideoCodec::Jpeg]);
    Some(CallVideoCapabilities {
        send_codecs,
        receive_codecs,
        max_width: Some(640),
        max_height: Some(480),
        max_fps: Some(15),
    })
}

/// One encoded outgoing video frame ready to wrap in `WXCM` v3 (or preview in UI).
#[derive(Clone, Debug)]
pub struct CapturedVideoFrame {
    pub codec: CallVideoCodec,
    pub flags: u16,
    pub timestamp_micros: u64,
    pub bytes: Vec<u8>,
}

/// Latest-frame drop-oldest slot for independent MJPEG frames so slow UI consumers
/// always receive the freshest camera frame without polling jitter or queue lag.
struct LatestJpegSlot {
    state: Mutex<(Option<CapturedVideoFrame>, bool)>,
    notify: Notify,
}

impl LatestJpegSlot {
    fn new() -> Self {
        Self {
            state: Mutex::new((None, false)),
            notify: Notify::new(),
        }
    }

    fn publish(&self, frame: CapturedVideoFrame) {
        if let Ok(mut guard) = self.state.lock() {
            guard.0 = Some(frame);
        }
        self.notify.notify_one();
    }

    fn close(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.1 = true;
        }
        self.notify.notify_waiters();
    }

    fn try_take(&self) -> Option<CapturedVideoFrame> {
        self.state.lock().ok().and_then(|mut guard| guard.0.take())
    }

    async fn recv_latest(&self) -> Option<CapturedVideoFrame> {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut guard = self.state.lock().ok()?;
                if let Some(frame) = guard.0.take() {
                    return Some(frame);
                }
                if guard.1 {
                    return None;
                }
            }
            notified.await;
        }
    }
}

struct CaptureWorker {
    child: Child,
    stop: Arc<AtomicBool>,
    reader: JoinHandle<()>,
    stderr_reader: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    frames: mpsc::Receiver<CapturedVideoFrame>,
    latest_jpeg: Option<Arc<LatestJpegSlot>>,
    using_videotoolbox: bool,
    resolved_device: Option<String>,
}

/// Live FFmpeg camera capture and encoder subprocess.
///
/// Spawned only while the local camera is enabled in a connected call or an
/// explicit pre-call preview, and terminated immediately when stopped.
pub struct LocalVideoCapture {
    source: CameraSource,
    resolved_device: Option<String>,
    format: CallVideoFormat,
    ffmpeg_path: PathBuf,
    allow_videotoolbox: bool,
    using_videotoolbox: bool,
    received_any_frame: bool,
    fallback_pending_latch: bool,
    child: Option<Child>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    stderr_reader: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    frames: mpsc::Receiver<CapturedVideoFrame>,
    latest_jpeg: Option<Arc<LatestJpegSlot>>,
    buffered: VecDeque<CapturedVideoFrame>,
    wait_for_keyframe: bool,
    started_at: Instant,
}

impl LocalVideoCapture {
    pub fn start(source: &CameraSource, format: CallVideoFormat) -> Result<Self> {
        Self::start_with_ffmpeg(source, format, None)
    }

    pub fn start_with_ffmpeg(
        source: &CameraSource,
        format: CallVideoFormat,
        override_ffmpeg: Option<&Path>,
    ) -> Result<Self> {
        Self::start_inner(source, format, override_ffmpeg, videotoolbox_enabled())
    }

    fn start_inner(
        source: &CameraSource,
        format: CallVideoFormat,
        override_ffmpeg: Option<&Path>,
        allow_videotoolbox: bool,
    ) -> Result<Self> {
        ensure!(!source.is_off(), "camera source is set to off");
        let ffmpeg = find_ffmpeg(override_ffmpeg).context(
            "ffmpeg is required for outgoing camera capture; install ffmpeg or pass --camera-off",
        )?;
        let started_at = Instant::now();
        let worker = spawn_capture(
            &ffmpeg,
            source,
            None,
            format,
            started_at,
            allow_videotoolbox,
            true,
        )?;
        Ok(Self {
            source: source.clone(),
            resolved_device: worker.resolved_device,
            format,
            ffmpeg_path: ffmpeg,
            allow_videotoolbox,
            using_videotoolbox: worker.using_videotoolbox,
            received_any_frame: false,
            fallback_pending_latch: false,
            child: Some(worker.child),
            stop: worker.stop,
            reader: Some(worker.reader),
            stderr_reader: worker.stderr_reader,
            stderr_buf: worker.stderr_buf,
            frames: worker.frames,
            latest_jpeg: worker.latest_jpeg,
            buffered: VecDeque::with_capacity(16),
            wait_for_keyframe: false,
            started_at,
        })
    }

    /// Start a standalone MJPEG camera capture for local pre-call preview.
    pub fn start_preview(
        source: &CameraSource,
        max_width: u16,
        max_height: u16,
        max_fps: u8,
        override_ffmpeg: Option<&Path>,
    ) -> Result<Self> {
        let format = CallVideoFormat {
            codec: CallVideoCodec::Jpeg,
            mode: CallVideoMode::Transcoded,
            max_width,
            max_height,
            max_fps,
            bitrate_kbps: None,
        };
        Self::start_with_ffmpeg(source, format, override_ffmpeg)
    }

    /// Await the freshest available captured frame without fixed-interval polling.
    /// Returns `None` once the capture worker exits.
    pub async fn recv_latest(&mut self) -> Option<CapturedVideoFrame> {
        loop {
            if let Some(slot) = self.latest_jpeg.clone() {
                return slot.recv_latest().await;
            }
            if let Some(frame) = self.try_recv() {
                return Some(frame);
            }
            if let Some(first) = self.frames.recv().await {
                if self.format.codec == CallVideoCodec::Jpeg {
                    let mut latest = first;
                    while let Ok(frame) = self.frames.try_recv() {
                        latest = frame;
                    }
                    return Some(latest);
                }
                self.buffered.push_back(first);
                if let Some(frame) = self.try_recv() {
                    return Some(frame);
                }
                continue;
            }
            if self.using_videotoolbox
                && !self.received_any_frame
                && self.try_fallback_to_software()
            {
                continue;
            }
            return None;
        }
    }

    pub fn try_recv(&mut self) -> Option<CapturedVideoFrame> {
        if let Some(slot) = &self.latest_jpeg {
            return slot.try_take();
        }
        if self.format.codec == CallVideoCodec::Jpeg {
            // Standalone JPEG frames are independent; always keep the freshest frame.
            let mut latest = None;
            while let Ok(frame) = self.frames.try_recv() {
                latest = Some(frame);
            }
            return latest;
        }
        // Inter-frame H.265/H.264 must deliver FIFO so IDR keyframes and reference
        // P-frames are never dropped; only skip ahead when a newer self-contained
        // keyframe (IDR + inline parameter sets) is already ready. If overflow occurs,
        // wait for the next keyframe rather than forwarding broken P-frame references.
        let mut disconnected = false;
        loop {
            match self.frames.try_recv() {
                Ok(frame) => {
                    let is_idr_with_config = frame.flags & (FLAG_KEYFRAME | FLAG_CODEC_CONFIG)
                        == (FLAG_KEYFRAME | FLAG_CODEC_CONFIG);
                    if is_idr_with_config {
                        self.buffered.clear();
                        self.wait_for_keyframe = false;
                        self.buffered.push_back(frame);
                    } else if self.wait_for_keyframe {
                        continue;
                    } else if self.buffered.len() >= 32 {
                        self.wait_for_keyframe = true;
                    } else {
                        self.buffered.push_back(frame);
                    }
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if let Some(frame) = self.buffered.pop_front() {
            self.note_frame_produced();
            return Some(frame);
        }
        if disconnected && self.using_videotoolbox && !self.received_any_frame {
            self.try_fallback_to_software();
        }
        None
    }

    /// Returns whether the capture subprocess is no longer running.
    ///
    /// Non-blocking (`try_wait`); latency-sensitive audio loops can check this
    /// before offloading [`Self::request_keyframe`] to a blocking worker thread.
    pub fn has_exited(&mut self) -> bool {
        self.child
            .as_mut()
            .is_none_or(|child| matches!(child.try_wait(), Ok(Some(_)) | Err(_)))
    }

    /// Recover an exited capture subprocess.
    ///
    /// Capture pipelines already emit inline-header IDR keyframes every 1.0 s, so
    /// this returns immediately without spawning anything while the subprocess is
    /// still running. When it has unexpectedly exited, recovery may re-enumerate
    /// OS cameras (to verify macOS AVFoundation indices against shifted screen
    /// captures); callers on latency-sensitive audio loops should check
    /// [`Self::has_exited`] and invoke this from a blocking background task.
    pub fn request_keyframe(&mut self) -> Result<()> {
        if !self.has_exited() {
            return Ok(());
        }
        if self.using_videotoolbox && !self.received_any_frame {
            match self.try_fallback_to_software_outcome() {
                FallbackOutcome::Respawned => return Ok(()),
                FallbackOutcome::EncoderUnavailable => bail!("video encoder unavailable"),
                FallbackOutcome::InputError => {}
            }
        }
        self.stop_worker();
        // Never forward reference frames from the old encoder after a restart,
        // and never attribute a later input-recovery restart to VideoToolbox failure.
        self.buffered.clear();
        self.wait_for_keyframe = true;
        self.fallback_pending_latch = false;
        #[cfg(target_os = "macos")]
        if let CameraSource::Device(id) = &self.source {
            if id.bytes().all(|byte| byte.is_ascii_digit()) {
                // A previously verified numeric AVFoundation index can shift onto a
                // screen-capture source if a camera was unplugged. Re-verify against
                // a fresh camera list before reopening.
                ensure!(
                    list_cameras_fresh_with_ffmpeg(Some(&self.ffmpeg_path))
                        .iter()
                        .any(|camera| camera.id == *id),
                    "camera_unavailable"
                );
            }
        }
        let worker = spawn_capture(
            &self.ffmpeg_path,
            &self.source,
            None,
            self.format,
            self.started_at,
            self.allow_videotoolbox,
            true,
        )?;
        self.install_worker(worker);
        Ok(())
    }

    fn note_frame_produced(&mut self) {
        if !self.received_any_frame {
            self.received_any_frame = true;
            if self.fallback_pending_latch {
                self.fallback_pending_latch = false;
                mark_videotoolbox_failed(&self.ffmpeg_path, self.format.codec);
            }
        }
    }

    fn read_stderr_summary(&self) -> String {
        self.stderr_buf
            .lock()
            .map(|buf| {
                String::from_utf8_lossy(&buf)
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
            .unwrap_or_default()
    }

    fn try_fallback_to_software(&mut self) -> bool {
        matches!(
            self.try_fallback_to_software_outcome(),
            FallbackOutcome::Respawned
        )
    }

    fn try_fallback_to_software_outcome(&mut self) -> FallbackOutcome {
        self.stop_worker();
        let stderr = self.read_stderr_summary();
        self.using_videotoolbox = false;
        self.buffered.clear();
        self.wait_for_keyframe = true;

        // Only treat pre-first-frame exits with encoder diagnostics (or an abrupt
        // silent crash) as VideoToolbox failures. Input/device errors (busy camera,
        // denied permission, unplugged USB device) must not respawn on a potentially
        // shifted macOS device index or permanently disable VideoToolbox.
        if !stderr.is_empty() && !stderr_suggests_encoder_failure(&stderr) {
            debug_call(
                "video-cap",
                format_args!(
                    "capture {:?} exited before first frame due to input error (keeping VideoToolbox enabled): {stderr}",
                    self.format.codec
                ),
            );
            return FallbackOutcome::InputError;
        }

        let caps = probe_ffmpeg_capabilities(Some(&self.ffmpeg_path));
        if !has_software_encoder(&caps, self.format.codec) {
            if stderr_suggests_encoder_failure(&stderr) {
                mark_videotoolbox_failed(&self.ffmpeg_path, self.format.codec);
            }
            debug_call(
                "video-cap",
                format_args!(
                    "VideoToolbox {:?} exited before first frame with no software fallback: {}",
                    self.format.codec,
                    if stderr.is_empty() {
                        "(no stderr)"
                    } else {
                        &stderr
                    }
                ),
            );
            return FallbackOutcome::EncoderUnavailable;
        }
        debug_call(
            "video-cap",
            format_args!(
                "VideoToolbox {:?} exited before first frame; falling back to software encoder: {}",
                self.format.codec,
                if stderr.is_empty() {
                    "(no stderr)"
                } else {
                    &stderr
                }
            ),
        );
        // Reuse the concrete device resolved at initial startup so fallback never
        // blocks the caller's audio loop re-enumerating cameras.
        match spawn_capture(
            &self.ffmpeg_path,
            &self.source,
            self.resolved_device.as_deref(),
            self.format,
            self.started_at,
            false,
            false,
        ) {
            Ok(worker) => {
                self.allow_videotoolbox = false;
                self.fallback_pending_latch = true;
                self.install_worker(worker);
                FallbackOutcome::Respawned
            }
            Err(error) => {
                debug_call(
                    "video-cap",
                    format_args!("software video fallback failed to start: {error:#}"),
                );
                FallbackOutcome::EncoderUnavailable
            }
        }
    }

    fn install_worker(&mut self, worker: CaptureWorker) {
        self.child = Some(worker.child);
        self.stop = worker.stop;
        self.reader = Some(worker.reader);
        self.stderr_reader = worker.stderr_reader;
        self.stderr_buf = worker.stderr_buf;
        self.frames = worker.frames;
        self.latest_jpeg = worker.latest_jpeg;
        self.using_videotoolbox = worker.using_videotoolbox;
        self.resolved_device = worker.resolved_device;
    }

    fn stop_worker(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.reader.take() {
            join_reader(handle);
        }
        if let Some(handle) = self.stderr_reader.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LocalVideoCapture {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

fn resolve_device_input(
    source: &CameraSource,
    ffmpeg: &Path,
    allow_fresh_probe: bool,
) -> Result<String> {
    match source {
        CameraSource::Device(device) => Ok(device.clone()),
        CameraSource::Auto => {
            #[cfg(target_os = "macos")]
            let cameras = if allow_fresh_probe {
                // AVFoundation camera indices can shift into the screen-capture range.
                list_cameras_fresh_with_ffmpeg(Some(ffmpeg))
            } else {
                list_cameras_with_ffmpeg(Some(ffmpeg))
            };
            #[cfg(not(target_os = "macos"))]
            let cameras = {
                let _ = allow_fresh_probe;
                list_cameras_with_ffmpeg(Some(ffmpeg))
            };
            if let Some(first) = cameras.into_iter().next() {
                return Ok(first.id);
            }
            #[cfg(target_os = "macos")]
            {
                bail!("no local camera found; connect a camera, pass --camera test, or pass --camera-off")
            }
            #[cfg(target_os = "linux")]
            {
                bail!("no local camera found; connect a camera, pass --camera test, or pass --camera-off");
            }
            #[cfg(target_os = "windows")]
            {
                bail!("no local camera found; connect a camera, pass --camera DEVICE_NAME, --camera test, or --camera-off")
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            {
                bail!("no default camera capture backend; pass --camera test or --camera-off")
            }
        }
        CameraSource::Off
        | CameraSource::Test
        | CameraSource::Smpte
        | CameraSource::Color(_)
        | CameraSource::File(_) => {
            unreachable!("handled before resolve_device_input")
        }
    }
}

enum FallbackOutcome {
    Respawned,
    EncoderUnavailable,
    InputError,
}

fn spawn_stderr_drain(
    stderr: Option<std::process::ChildStderr>,
    thread_name: &str,
) -> (Arc<Mutex<Vec<u8>>>, Option<JoinHandle<()>>) {
    let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr_reader = stderr.and_then(|mut stream| {
        let buf = stderr_buf.clone();
        thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || {
                let mut chunk = [0u8; 1024];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Ok(mut guard) = buf.lock() {
                                let remaining =
                                    MAX_CAPTURE_STDERR_BYTES.saturating_sub(guard.len());
                                if remaining > 0 {
                                    guard.extend_from_slice(&chunk[..n.min(remaining)]);
                                }
                            }
                        }
                    }
                }
            })
            .ok()
    });
    (stderr_buf, stderr_reader)
}

fn format_stderr_summary(stderr_buf: &Arc<Mutex<Vec<u8>>>) -> String {
    stderr_buf
        .lock()
        .map(|buf| {
            String::from_utf8_lossy(&buf)
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .unwrap_or_default()
}

fn resolve_h26x_encoder(
    ffmpeg: &Path,
    codec: CallVideoCodec,
    allow_videotoolbox: bool,
) -> Result<bool> {
    let pre_rotate_ccw = matches!(codec, CallVideoCodec::H265 | CallVideoCodec::H264);
    let caps = probe_ffmpeg_capabilities(Some(ffmpeg));
    let videotoolbox =
        pre_rotate_ccw && can_use_videotoolbox(ffmpeg, codec, &caps, allow_videotoolbox);
    if !videotoolbox && pre_rotate_ccw {
        ensure!(
            has_software_encoder(&caps, codec),
            "ffmpeg has no available {:?} encoder",
            codec
        );
    }
    Ok(videotoolbox)
}

#[allow(clippy::too_many_arguments)]
fn append_camera_input_args(
    cmd: &mut Command,
    ffmpeg: &Path,
    source: &CameraSource,
    pre_resolved_device: Option<&str>,
    width: u16,
    height: u16,
    fps: u8,
    allow_fresh_probe: bool,
) -> Result<Option<String>> {
    match source {
        CameraSource::Test => {
            cmd.args([
                "-re",
                "-f",
                "lavfi",
                "-i",
                &format!("testsrc2=size={width}x{height}:rate={fps}"),
            ]);
            Ok(None)
        }
        CameraSource::Smpte => {
            cmd.args([
                "-re",
                "-f",
                "lavfi",
                "-i",
                &format!("smptebars=size={width}x{height}:rate={fps}"),
            ]);
            Ok(None)
        }
        CameraSource::Color(spec) => {
            ensure!(
                !spec.is_empty()
                    && spec.len() <= 32
                    && spec
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'#' | b'@' | b'.')),
                "invalid color specification: {spec}"
            );
            cmd.args([
                "-re",
                "-f",
                "lavfi",
                "-i",
                &format!("color=c={spec}:size={width}x{height}:rate={fps}"),
            ]);
            Ok(None)
        }
        CameraSource::File(path) => {
            ensure!(path.is_file(), "camera file not found: {}", path.display());
            let canonical = std::fs::canonicalize(path)
                .with_context(|| format!("failed to resolve camera file: {}", path.display()))?;
            let mut input = std::ffi::OsString::from("file:");
            input.push(canonical.as_os_str());
            cmd.args(["-re", "-stream_loop", "-1", "-i"]);
            cmd.arg(input);
            Ok(None)
        }
        CameraSource::Auto | CameraSource::Device(_) => {
            let device = match pre_resolved_device {
                Some(device) => device.to_owned(),
                None => resolve_device_input(source, ffmpeg, allow_fresh_probe)?,
            };
            cmd.args(["-fflags", "nobuffer", "-flags", "low_delay"]);
            #[cfg(target_os = "linux")]
            {
                cmd.args([
                    "-f",
                    "v4l2",
                    "-framerate",
                    &fps.to_string(),
                    "-video_size",
                    &format!("{width}x{height}"),
                    "-i",
                    &device,
                ]);
            }
            #[cfg(target_os = "macos")]
            {
                // Request 30 fps from AVFoundation (omitting `-framerate` falls back to FFmpeg's
                // 29.97 ntsc default, which some Apple Silicon FaceTime/Continuity cameras reject);
                // the output `frame_rate_filter` below enforces the negotiated call rate.
                cmd.args(["-f", "avfoundation", "-framerate", "30", "-i", &device]);
            }
            #[cfg(target_os = "windows")]
            {
                // Let DirectShow negotiate the webcam's native rate; `frame_rate_filter` throttles output.
                cmd.args(["-f", "dshow", "-i", &format!("video={device}")]);
            }
            Ok(Some(device))
        }
        CameraSource::Off => bail!("camera source is off"),
    }
}

/// FFmpeg's option for repeating or dropping frames to fit the output rate.
fn frame_sync_option(ffmpeg: &Path) -> &'static str {
    if probe_ffmpeg_capabilities(Some(ffmpeg)).fps_mode {
        "-fps_mode"
    } else {
        "-vsync"
    }
}

/// Limit frames to `fps` without holding any back. FFmpeg's `fps` filter only passes a frame
/// on once the next one arrives. A quarter of a frame period is allowed for timing jitter, and
/// frames that arrive together after a stall still keep a minimum spacing.
fn frame_rate_filter(fps: u8) -> String {
    format!(
        "select='if(isnan(t),1,if(gte(t,ld(0)-0.25/{fps})*(isnan(prev_selected_t)+gte(t-prev_selected_t,0.4/{fps})),st(0,max(ld(0)+1/{fps},t-0.5/{fps}));1,0))'"
    )
}

fn append_encoder_output_args(
    cmd: &mut Command,
    ffmpeg: &Path,
    format: CallVideoFormat,
    fps: u8,
    videotoolbox: bool,
    jpeg_quality: &str,
) {
    let gop = u32::from(fps).max(1);
    let kbps = encoder_kbps(format);
    let bitrate = format!("{kbps}k");
    let maxrate = format!("{}k", kbps.saturating_mul(3) / 2);
    let bufsize = format!("{kbps}k");

    // Repeat frames for a slow camera, to keep the bitrate and the one-second keyframe interval.
    // Independent images gain nothing from it, and the repeats would hide newer ones.
    let frame_sync = frame_sync_option(ffmpeg);
    if format.codec == CallVideoCodec::Jpeg {
        // Frames keep their own times; the default time base could round two to the same one.
        cmd.args([frame_sync, "passthrough", "-enc_time_base", "1/1000"]);
    } else {
        cmd.args(["-r", &fps.to_string(), frame_sync, "cfr"]);
    }
    match (format.codec, videotoolbox) {
        (_, true) => {
            cmd.args([
                "-pix_fmt",
                "yuv420p",
                "-flush_packets",
                "1",
                "-f",
                "yuv4mpegpipe",
                "pipe:1",
            ]);
        }
        (CallVideoCodec::H265, false) => {
            let x265_params = format!(
                "repeat-headers=1:open-gop=0:bframes=0:frame-threads=1:keyint={gop}:min-keyint=1:scenecut=0:rc-lookahead=0:log-level=error"
            );
            cmd.args([
                "-c:v",
                "libx265",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-pix_fmt",
                "yuv420p",
                "-b:v",
                &bitrate,
                "-maxrate",
                &maxrate,
                "-bufsize",
                &bufsize,
                "-x265-params",
                &x265_params,
                "-flush_packets",
                "1",
                "-f",
                "avi",
                "pipe:1",
            ]);
        }
        (CallVideoCodec::H264, false) => {
            cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-pix_fmt",
                "yuv420p",
                "-g",
                &gop.to_string(),
                "-keyint_min",
                "1",
                "-sc_threshold",
                "0",
                "-bf",
                "0",
                "-b:v",
                &bitrate,
                "-maxrate",
                &maxrate,
                "-bufsize",
                &bufsize,
                "-x264-params",
                "repeat-headers=1:threads=1",
                "-flush_packets",
                "1",
                "-f",
                "avi",
                "pipe:1",
            ]);
        }
        (CallVideoCodec::Jpeg, false) => {
            cmd.args([
                "-strict",
                "unofficial",
                "-c:v",
                "mjpeg",
                // With a fixed quality the encoder otherwise uses frame threads, which hold
                // a frame back.
                "-threads",
                "1",
                "-pix_fmt",
                "yuv420p",
                "-color_range",
                "pc",
                "-q:v",
                jpeg_quality,
                "-flush_packets",
                "1",
                "-f",
                "mjpeg",
                "pipe:1",
            ]);
        }
    }
}

fn spawn_capture(
    ffmpeg: &Path,
    source: &CameraSource,
    pre_resolved_device: Option<&str>,
    format: CallVideoFormat,
    started_at: Instant,
    allow_videotoolbox: bool,
    allow_fresh_probe: bool,
) -> Result<CaptureWorker> {
    let width = format.max_width.clamp(160, 640) & !1;
    let height = format.max_height.clamp(120, 480) & !1;
    let max_fps = if format.codec == CallVideoCodec::Jpeg {
        30
    } else {
        15
    };
    let fps = format.max_fps.clamp(1, max_fps);

    // Pre-rotate outgoing wire H.265/H.264 90° CCW to match mobile/conference WeChat receivers
    // (which apply +90° CW display rotation). Keep JPEG unrotated for local pre-call previews
    // and daemon-side transcoded TX.
    let pre_rotate_ccw = matches!(format.codec, CallVideoCodec::H265 | CallVideoCodec::H264);
    let using_videotoolbox = resolve_h26x_encoder(ffmpeg, format.codec, allow_videotoolbox)?;

    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    let resolved_device = append_camera_input_args(
        &mut cmd,
        ffmpeg,
        source,
        pre_resolved_device,
        width,
        height,
        fps,
        allow_fresh_probe,
    )?;

    let rate = frame_rate_filter(fps);
    let range = raw_range(using_videotoolbox);
    let scale = match format.codec {
        CallVideoCodec::H265 | CallVideoCodec::H264 => format!(
            "{rate},scale=w='min(iw,{width})':h='min(ih,{height})':force_original_aspect_ratio=decrease,scale=trunc(iw/2)*2:trunc(ih/2)*2{range},transpose=2"
        ),
        CallVideoCodec::Jpeg => format!(
            "{rate},scale=w='min(iw,{width})':h='min(ih,{height})':force_original_aspect_ratio=decrease:out_range=full,scale=trunc(iw/2)*2:trunc(ih/2)*2:out_range=full"
        ),
    };
    cmd.args(["-vf", &scale, "-an", "-sn", "-dn"]);

    append_encoder_output_args(&mut cmd, ffmpeg, format, fps, using_videotoolbox, "7");

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg camera capture")?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("missing ffmpeg video stdout");
    };
    let (stderr_buf, stderr_reader) = spawn_stderr_drain(child.stderr.take(), "wx-call-video-err");
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let codec = format.codec;
    let latest_jpeg = (codec == CallVideoCodec::Jpeg).then(|| Arc::new(LatestJpegSlot::new()));
    let worker_jpeg = latest_jpeg.clone();
    let worker_stderr = stderr_buf.clone();
    let channel_cap = if codec == CallVideoCodec::Jpeg { 1 } else { 32 };
    let (tx, rx) = mpsc::channel(channel_cap);
    let reader = match thread::Builder::new()
        .name("wx-call-video-cap".into())
        .spawn(move || {
            let rotation_flags = if pre_rotate_ccw { FLAG_ROTATE_90 } else { 0 };
            if using_videotoolbox {
                return read_raw_stream(
                    stdout,
                    format,
                    fps,
                    rotation_flags,
                    &worker_stop,
                    started_at,
                    tx,
                    &worker_stderr,
                );
            }
            read_captured_stream(
                stdout,
                codec,
                rotation_flags,
                worker_stop,
                started_at,
                tx,
                worker_jpeg,
            )
        }) {
        Ok(reader) => reader,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(handle) = stderr_reader {
                let _ = handle.join();
            }
            return Err(error).context("failed to spawn video capture reader");
        }
    };
    Ok(CaptureWorker {
        child,
        stop,
        reader,
        stderr_reader,
        stderr_buf,
        frames: rx,
        latest_jpeg,
        using_videotoolbox,
        resolved_device,
    })
}

enum CameraFrameSink {
    Encoder(std::sync::mpsc::SyncSender<Vec<u8>>),
    JpegPassthrough(Arc<LatestJpegSlot>),
}

struct CameraStageWorker {
    child: Child,
    stop: Arc<AtomicBool>,
    reader: JoinHandle<()>,
    stderr_reader: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    self_view: Arc<LatestJpegSlot>,
    sink: Arc<Mutex<Option<CameraFrameSink>>>,
}

struct EncoderWorker {
    child: Child,
    stop: Arc<AtomicBool>,
    writer: JoinHandle<()>,
    reader: JoinHandle<()>,
    stderr_reader: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    input_tx: std::sync::mpsc::SyncSender<Vec<u8>>,
    frames: mpsc::Receiver<CapturedVideoFrame>,
    using_videotoolbox: bool,
}

struct AttachedEncoder {
    format: CallVideoFormat,
    allow_videotoolbox: bool,
    using_videotoolbox: bool,
    received_any_frame: bool,
    fallback_pending_latch: bool,
    worker: Option<EncoderWorker>,
    jpeg_passthrough: Option<Arc<LatestJpegSlot>>,
    buffered: VecDeque<CapturedVideoFrame>,
    wait_for_keyframe: bool,
}

impl AttachedEncoder {
    fn stop_worker(&mut self, sink: &Arc<Mutex<Option<CameraFrameSink>>>) {
        if let Ok(mut guard) = sink.lock() {
            *guard = None;
        }
        self.jpeg_passthrough = None;
        if let Some(mut worker) = self.worker.take() {
            worker.stop.store(true, Ordering::Release);
            drop(worker.input_tx);
            let _ = worker.child.kill();
            let _ = worker.child.wait();
            let _ = worker.writer.join();
            join_reader(worker.reader);
            if let Some(handle) = worker.stderr_reader {
                let _ = handle.join();
            }
        }
    }
}

/// Two-stage local camera capture with an attachable wire encoder.
///
/// Stage 1 opens the camera once and streams unrotated MJPEG frames for live
/// local self-view (during preview, dialing/ringing, and connected calls).
/// Stage 2 attaches when a call connects and encodes those frames to the
/// negotiated wire codec (H.265/H.264 with macOS VideoToolbox + software
/// fallback, or direct JPEG passthrough) without reopening the camera or
/// decoding H.26x back for self-view.
pub struct LocalCameraCapture {
    source: CameraSource,
    capture_width: u16,
    capture_height: u16,
    capture_fps: u8,
    ffmpeg_path: PathBuf,
    allow_videotoolbox: bool,
    started_at: Instant,
    stage1: Option<CameraStageWorker>,
    desired_encoder_format: Option<CallVideoFormat>,
    encoder: Option<AttachedEncoder>,
}

impl LocalCameraCapture {
    /// Open the local camera for unrotated MJPEG self-view capture. No wire
    /// encoder starts until [`Self::attach_encoder`] is called.
    pub fn start(
        source: &CameraSource,
        max_width: u16,
        max_height: u16,
        max_fps: u8,
        override_ffmpeg: Option<&Path>,
    ) -> Result<Self> {
        Self::start_inner(
            source,
            max_width,
            max_height,
            max_fps,
            override_ffmpeg,
            videotoolbox_enabled(),
        )
    }

    fn start_inner(
        source: &CameraSource,
        max_width: u16,
        max_height: u16,
        max_fps: u8,
        override_ffmpeg: Option<&Path>,
        allow_videotoolbox: bool,
    ) -> Result<Self> {
        ensure!(!source.is_off(), "camera source is set to off");
        let ffmpeg = find_ffmpeg(override_ffmpeg).context(
            "ffmpeg is required for outgoing camera capture; install ffmpeg or pass --camera-off",
        )?;
        let capture_width = max_width.clamp(160, 640) & !1;
        let capture_height = max_height.clamp(120, 480) & !1;
        let capture_fps = max_fps.clamp(1, 30);
        let started_at = Instant::now();
        let stage1 = spawn_camera_stage(
            &ffmpeg,
            source,
            capture_width,
            capture_height,
            capture_fps,
            started_at,
        )?;
        Ok(Self {
            source: source.clone(),
            capture_width,
            capture_height,
            capture_fps,
            ffmpeg_path: ffmpeg,
            allow_videotoolbox,
            started_at,
            stage1: Some(stage1),
            desired_encoder_format: None,
            encoder: None,
        })
    }

    /// Return the latest unrotated self-view JPEG without blocking.
    pub fn try_recv_self_view(&self) -> Option<Vec<u8>> {
        Some(self.stage1.as_ref()?.self_view.try_take()?.bytes)
    }

    /// Await the latest unrotated self-view JPEG; returns `None` once Stage 1 exits.
    pub async fn recv_latest_self_view(&self) -> Option<Vec<u8>> {
        let slot = self.stage1.as_ref()?.self_view.clone();
        Some(slot.recv_latest().await?.bytes)
    }

    /// Return the currently attached wire encoder format, if any.
    pub fn active_encoder_format(&self) -> Option<CallVideoFormat> {
        self.encoder.as_ref().map(|enc| enc.format)
    }

    /// Check whether the underlying Stage 1 camera capture process is still alive.
    pub fn is_camera_alive(&mut self) -> bool {
        self.stage1
            .as_mut()
            .is_some_and(|stage| matches!(stage.child.try_wait(), Ok(None)))
    }

    /// Returns whether Stage 1 capture or an attached Stage 2 encoder subprocess
    /// has unexpectedly exited (or needs re-attachment after an earlier failure).
    ///
    /// Non-blocking (`try_wait`); latency-sensitive audio loops can check this
    /// before offloading [`Self::request_keyframe`] to a blocking worker thread.
    pub fn has_exited(&mut self) -> bool {
        if !self.is_camera_alive() {
            return true;
        }
        let Some(enc) = self.encoder.as_mut() else {
            return self.desired_encoder_format.is_some();
        };
        if enc.jpeg_passthrough.is_some() {
            return false;
        }
        enc.worker
            .as_mut()
            .is_none_or(|w| matches!(w.child.try_wait(), Ok(Some(_)) | Err(_)))
    }

    #[cfg(test)]
    fn stage1_pid(&self) -> Option<u32> {
        self.stage1.as_ref().map(|stage| stage.child.id())
    }

    /// Attach or update the Stage 2 wire video encoder without reopening the camera.
    pub fn attach_encoder(&mut self, format: CallVideoFormat) -> Result<()> {
        self.desired_encoder_format = Some(format);
        if let Some(existing) = self.encoder.as_mut() {
            if existing.format == format {
                let alive = existing.jpeg_passthrough.is_some()
                    || existing
                        .worker
                        .as_mut()
                        .is_some_and(|w| matches!(w.child.try_wait(), Ok(None)));
                if alive {
                    return Ok(());
                }
            }
        }
        self.stop_encoder();
        let sink = self
            .stage1
            .as_ref()
            .context("camera capture is not running")?
            .sink
            .clone();

        if format.codec == CallVideoCodec::Jpeg {
            let slot = Arc::new(LatestJpegSlot::new());
            if let Ok(mut guard) = sink.lock() {
                *guard = Some(CameraFrameSink::JpegPassthrough(slot.clone()));
            }
            self.encoder = Some(AttachedEncoder {
                format,
                allow_videotoolbox: false,
                using_videotoolbox: false,
                received_any_frame: false,
                fallback_pending_latch: false,
                worker: None,
                jpeg_passthrough: Some(slot),
                buffered: VecDeque::new(),
                wait_for_keyframe: false,
            });
            return Ok(());
        }

        let worker = spawn_video_encoder(
            &self.ffmpeg_path,
            format,
            self.started_at,
            self.allow_videotoolbox,
        )?;
        let input_tx = worker.input_tx.clone();
        let using_videotoolbox = worker.using_videotoolbox;
        if let Ok(mut guard) = sink.lock() {
            *guard = Some(CameraFrameSink::Encoder(input_tx));
        }
        self.encoder = Some(AttachedEncoder {
            format,
            allow_videotoolbox: self.allow_videotoolbox,
            using_videotoolbox,
            received_any_frame: false,
            fallback_pending_latch: false,
            worker: Some(worker),
            jpeg_passthrough: None,
            buffered: VecDeque::with_capacity(16),
            wait_for_keyframe: false,
        });
        Ok(())
    }

    /// Stop Stage 2 wire encoding while keeping Stage 1 camera capture and self-view running.
    pub fn detach_encoder(&mut self) {
        self.desired_encoder_format = None;
        self.stop_encoder();
    }

    fn stop_encoder(&mut self) {
        if let Some(mut enc) = self.encoder.take() {
            if let Some(stage1) = self.stage1.as_ref() {
                enc.stop_worker(&stage1.sink);
            } else {
                let dummy = Arc::new(Mutex::new(None));
                enc.stop_worker(&dummy);
            }
        }
    }

    /// Non-blocking drain of the next encoded wire frame from Stage 2.
    pub fn try_recv_encoded(&mut self) -> Option<CapturedVideoFrame> {
        let sink = self.stage1.as_ref()?.sink.clone();
        let enc = self.encoder.as_mut()?;
        if let Some(slot) = &enc.jpeg_passthrough {
            return slot.try_take();
        }
        let mut disconnected = false;
        if let Some(worker) = enc.worker.as_mut() {
            loop {
                match worker.frames.try_recv() {
                    Ok(frame) => {
                        let is_idr_with_config = frame.flags & (FLAG_KEYFRAME | FLAG_CODEC_CONFIG)
                            == (FLAG_KEYFRAME | FLAG_CODEC_CONFIG);
                        if is_idr_with_config {
                            enc.buffered.clear();
                            enc.wait_for_keyframe = false;
                            enc.buffered.push_back(frame);
                        } else if enc.wait_for_keyframe {
                            continue;
                        } else if enc.buffered.len() >= 32 {
                            enc.wait_for_keyframe = true;
                        } else {
                            enc.buffered.push_back(frame);
                        }
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if let Some(frame) = enc.buffered.pop_front() {
            if !enc.received_any_frame {
                enc.received_any_frame = true;
                if enc.fallback_pending_latch {
                    enc.fallback_pending_latch = false;
                    mark_videotoolbox_failed(&self.ffmpeg_path, enc.format.codec);
                }
            }
            return Some(frame);
        }
        if disconnected && enc.using_videotoolbox && !enc.received_any_frame {
            self.try_encoder_fallback_to_software(&sink);
        }
        None
    }

    /// Recover an exited Stage 2 encoder (without reopening Stage 1) or an exited
    /// Stage 1 camera capture.
    ///
    /// Returns immediately while both running stages are healthy. When Stage 1 has
    /// exited, recovery may re-enumerate OS cameras (to verify macOS AVFoundation
    /// indices against shifted screen captures); callers on latency-sensitive audio
    /// loops should check [`Self::has_exited`] and invoke this from a blocking task.
    pub fn request_keyframe(&mut self) -> Result<()> {
        // First recover Stage 1 only if the camera capture subprocess actually exited.
        let stage1_exited = !self.is_camera_alive();
        if stage1_exited {
            self.stop_encoder();
            self.stop_stage1();
            #[cfg(target_os = "macos")]
            if let CameraSource::Device(id) = &self.source {
                if id.bytes().all(|byte| byte.is_ascii_digit()) {
                    ensure!(
                        list_cameras_fresh_with_ffmpeg(Some(&self.ffmpeg_path))
                            .iter()
                            .any(|camera| camera.id == *id),
                        "camera_unavailable"
                    );
                }
            }
            let stage1 = spawn_camera_stage(
                &self.ffmpeg_path,
                &self.source,
                self.capture_width,
                self.capture_height,
                self.capture_fps,
                self.started_at,
            )?;
            self.stage1 = Some(stage1);
            if let Some(format) = self.desired_encoder_format {
                self.attach_encoder(format)?;
            }
            return Ok(());
        }

        // Stage 1 is healthy; re-attach Stage 2 if an earlier recovery left it unattached.
        if self.encoder.is_none() {
            if let Some(format) = self.desired_encoder_format {
                self.attach_encoder(format)?;
            }
            return Ok(());
        }

        // Check whether Stage 2 needs recovery without touching the camera.
        let Some(sink) = self.stage1.as_ref().map(|s| s.sink.clone()) else {
            return Ok(());
        };
        let Some(enc) = self.encoder.as_mut() else {
            return Ok(());
        };
        if enc.jpeg_passthrough.is_some() {
            return Ok(());
        }
        let enc_exited = enc
            .worker
            .as_mut()
            .is_none_or(|w| matches!(w.child.try_wait(), Ok(Some(_)) | Err(_)));
        if !enc_exited {
            return Ok(());
        }
        if enc.using_videotoolbox && !enc.received_any_frame {
            match self.try_encoder_fallback_to_software(&sink) {
                FallbackOutcome::Respawned => return Ok(()),
                FallbackOutcome::EncoderUnavailable => bail!("video encoder unavailable"),
                FallbackOutcome::InputError => {}
            }
        }
        let Some(enc) = self.encoder.as_mut() else {
            return Ok(());
        };
        let format = enc.format;
        let allow_vt = enc.allow_videotoolbox;
        enc.stop_worker(&sink);
        enc.buffered.clear();
        enc.wait_for_keyframe = true;
        enc.fallback_pending_latch = false;
        let worker = spawn_video_encoder(&self.ffmpeg_path, format, self.started_at, allow_vt)?;
        let input_tx = worker.input_tx.clone();
        enc.using_videotoolbox = worker.using_videotoolbox;
        enc.worker = Some(worker);
        if let Ok(mut guard) = sink.lock() {
            *guard = Some(CameraFrameSink::Encoder(input_tx));
        }
        Ok(())
    }

    fn try_encoder_fallback_to_software(
        &mut self,
        sink: &Arc<Mutex<Option<CameraFrameSink>>>,
    ) -> FallbackOutcome {
        let Some(enc) = self.encoder.as_mut() else {
            return FallbackOutcome::EncoderUnavailable;
        };
        let stderr_buf = enc.worker.as_ref().map(|w| w.stderr_buf.clone());
        enc.stop_worker(sink);
        let stderr = stderr_buf
            .as_ref()
            .map(format_stderr_summary)
            .unwrap_or_default();
        enc.using_videotoolbox = false;
        enc.buffered.clear();
        enc.wait_for_keyframe = true;

        if !stderr.is_empty() && !stderr_suggests_encoder_failure(&stderr) {
            debug_call(
                "video-enc",
                format_args!(
                    "encoder {:?} exited before first frame due to non-encoder error (keeping VideoToolbox enabled): {stderr}",
                    enc.format.codec
                ),
            );
            return FallbackOutcome::InputError;
        }

        let caps = probe_ffmpeg_capabilities(Some(&self.ffmpeg_path));
        if !has_software_encoder(&caps, enc.format.codec) {
            if stderr_suggests_encoder_failure(&stderr) {
                mark_videotoolbox_failed(&self.ffmpeg_path, enc.format.codec);
            }
            debug_call(
                "video-enc",
                format_args!(
                    "VideoToolbox {:?} encoder exited before first frame with no software fallback: {}",
                    enc.format.codec,
                    if stderr.is_empty() {
                        "(no stderr)"
                    } else {
                        &stderr
                    }
                ),
            );
            return FallbackOutcome::EncoderUnavailable;
        }
        debug_call(
            "video-enc",
            format_args!(
                "VideoToolbox {:?} encoder exited before first frame; falling back to software (camera unchanged): {}",
                enc.format.codec,
                if stderr.is_empty() {
                    "(no stderr)"
                } else {
                    &stderr
                }
            ),
        );
        match spawn_video_encoder(&self.ffmpeg_path, enc.format, self.started_at, false) {
            Ok(worker) => {
                let input_tx = worker.input_tx.clone();
                enc.allow_videotoolbox = false;
                enc.using_videotoolbox = false;
                enc.fallback_pending_latch = true;
                enc.worker = Some(worker);
                if let Ok(mut guard) = sink.lock() {
                    *guard = Some(CameraFrameSink::Encoder(input_tx));
                }
                FallbackOutcome::Respawned
            }
            Err(error) => {
                debug_call(
                    "video-enc",
                    format_args!("software Stage 2 encoder fallback failed to start: {error:#}"),
                );
                FallbackOutcome::EncoderUnavailable
            }
        }
    }

    fn stop_stage1(&mut self) {
        if let Some(mut stage1) = self.stage1.take() {
            stage1.stop.store(true, Ordering::Release);
            if let Ok(mut guard) = stage1.sink.lock() {
                *guard = None;
            }
            stage1.self_view.close();
            let _ = stage1.child.kill();
            let _ = stage1.child.wait();
            let _ = stage1.reader.join();
            if let Some(handle) = stage1.stderr_reader {
                let _ = handle.join();
            }
            let stderr = format_stderr_summary(&stage1.stderr_buf);
            if !stderr.is_empty() {
                debug_call("video-cam", format_args!("camera stage stderr: {stderr}"));
            }
        }
    }
}

impl Drop for LocalCameraCapture {
    fn drop(&mut self) {
        self.detach_encoder();
        self.stop_stage1();
    }
}

fn spawn_camera_stage(
    ffmpeg: &Path,
    source: &CameraSource,
    width: u16,
    height: u16,
    fps: u8,
    started_at: Instant,
) -> Result<CameraStageWorker> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    let _ = append_camera_input_args(&mut cmd, ffmpeg, source, None, width, height, fps, true)?;
    let rate = frame_rate_filter(fps);
    let filter = format!(
        "{rate},scale=w='min(iw,{width})':h='min(ih,{height})':force_original_aspect_ratio=decrease:out_range=full,scale=trunc(iw/2)*2:trunc(ih/2)*2:out_range=full"
    );
    cmd.args(["-vf", &filter, "-an", "-sn", "-dn"]);
    let mjpeg_format = CallVideoFormat {
        codec: CallVideoCodec::Jpeg,
        mode: CallVideoMode::Transcoded,
        max_width: width,
        max_height: height,
        max_fps: fps,
        bitrate_kbps: None,
    };
    append_encoder_output_args(&mut cmd, ffmpeg, mjpeg_format, fps, false, "4");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg camera capture stage")?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("missing ffmpeg camera stage stdout");
    };
    let (stderr_buf, stderr_reader) = spawn_stderr_drain(child.stderr.take(), "wx-call-cam-err");
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let self_view = Arc::new(LatestJpegSlot::new());
    let worker_self_view = self_view.clone();
    let sink: Arc<Mutex<Option<CameraFrameSink>>> = Arc::new(Mutex::new(None));
    let worker_sink = sink.clone();
    let reader = match thread::Builder::new()
        .name("wx-call-cam-read".into())
        .spawn(move || {
            read_camera_mjpeg_stream(
                stdout,
                &worker_stop,
                started_at,
                &worker_self_view,
                &worker_sink,
            )
        }) {
        Ok(reader) => reader,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(handle) = stderr_reader {
                let _ = handle.join();
            }
            return Err(error).context("failed to spawn camera stage reader");
        }
    };
    Ok(CameraStageWorker {
        child,
        stop,
        reader,
        stderr_reader,
        stderr_buf,
        self_view,
        sink,
    })
}

fn read_camera_mjpeg_stream(
    mut stdout: impl Read,
    stop: &AtomicBool,
    started_at: Instant,
    self_view: &LatestJpegSlot,
    sink: &Mutex<Option<CameraFrameSink>>,
) {
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut chunk = [0u8; 8192];
    while !stop.load(Ordering::Acquire) {
        let n = match stdout.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);
        let timestamp_micros = started_at.elapsed().as_micros() as u64;
        while let Some(bytes) = extract_jpeg_frame(&mut buf) {
            if bytes.len() > MAX_VIDEO_PAYLOAD_BYTES {
                continue;
            }
            if let Ok(mut guard) = sink.lock() {
                match guard.as_ref() {
                    Some(CameraFrameSink::Encoder(tx)) => {
                        if matches!(
                            tx.try_send(bytes.clone()),
                            Err(std::sync::mpsc::TrySendError::Disconnected(_))
                        ) {
                            *guard = None;
                        }
                    }
                    Some(CameraFrameSink::JpegPassthrough(slot)) => {
                        slot.publish(CapturedVideoFrame {
                            codec: CallVideoCodec::Jpeg,
                            flags: FLAG_KEYFRAME,
                            timestamp_micros,
                            bytes: bytes.clone(),
                        });
                    }
                    None => {}
                }
            }
            self_view.publish(CapturedVideoFrame {
                codec: CallVideoCodec::Jpeg,
                flags: FLAG_KEYFRAME,
                timestamp_micros,
                bytes,
            });
        }
    }
    if let Ok(guard) = sink.lock() {
        if let Some(CameraFrameSink::JpegPassthrough(slot)) = guard.as_ref() {
            slot.close();
        }
    }
    self_view.close();
}

fn spawn_video_encoder(
    ffmpeg: &Path,
    format: CallVideoFormat,
    started_at: Instant,
    allow_videotoolbox: bool,
) -> Result<EncoderWorker> {
    ensure!(
        matches!(format.codec, CallVideoCodec::H265 | CallVideoCodec::H264),
        "Stage 2 encoder supports H.265 and H.264 only"
    );
    let width = format.max_width.clamp(160, 640) & !1;
    let height = format.max_height.clamp(120, 480) & !1;
    let fps = format.max_fps.clamp(1, 15);
    let using_videotoolbox = resolve_h26x_encoder(ffmpeg, format.codec, allow_videotoolbox)?;

    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-flags",
        "low_delay",
        "-probesize",
        "32",
        "-analyzeduration",
        "0",
        "-f",
        "mpjpeg",
        "-i",
        "pipe:0",
    ]);
    // Pipe input has no capture times, so stamp frames as they arrive.
    let rate = frame_rate_filter(fps);
    let range = raw_range(using_videotoolbox);
    let scale = format!(
        "settb=1/1000,setpts='(RTCTIME-RTCSTART)/1000',{rate},scale=w='min(iw,{width})':h='min(ih,{height})':force_original_aspect_ratio=decrease,scale=trunc(iw/2)*2:trunc(ih/2)*2{range},transpose=2"
    );
    cmd.args(["-vf", &scale, "-an", "-sn", "-dn"]);
    append_encoder_output_args(&mut cmd, ffmpeg, format, fps, using_videotoolbox, "7");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start ffmpeg wire video encoder")?;
    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("missing ffmpeg video encoder stdin");
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("missing ffmpeg video encoder stdout");
    };
    let (stderr_buf, stderr_reader) = spawn_stderr_drain(child.stderr.take(), "wx-call-enc-err");
    let stop = Arc::new(AtomicBool::new(false));
    let (input_tx, input_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(2);
    let writer_stop = stop.clone();
    let writer = match thread::Builder::new()
        .name("wx-call-enc-in".into())
        .spawn(move || {
            while !writer_stop.load(Ordering::Acquire) {
                let Ok(bytes) = input_rx.recv() else {
                    break;
                };
                // The `mjpeg` demuxer finds the end of an image at the start of the next one.
                // `mpjpeg` takes the length up front and passes each image on at once.
                let part = format!(
                    "--frame\r\nContent-type: image/jpeg\r\nContent-length: {}\r\n\r\n",
                    bytes.len()
                );
                if stdin.write_all(part.as_bytes()).is_err()
                    || stdin.write_all(&bytes).is_err()
                    || stdin.write_all(b"\r\n").is_err()
                    || stdin.flush().is_err()
                {
                    break;
                }
            }
        }) {
        Ok(writer) => writer,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(handle) = stderr_reader {
                let _ = handle.join();
            }
            return Err(error).context("failed to spawn video encoder writer");
        }
    };
    let (tx, rx) = mpsc::channel(32);
    let reader_stop = stop.clone();
    let worker_stderr = stderr_buf.clone();
    let codec = format.codec;
    let reader = match thread::Builder::new()
        .name("wx-call-enc-out".into())
        .spawn(move || {
            if using_videotoolbox {
                return read_raw_stream(
                    stdout,
                    format,
                    fps,
                    FLAG_ROTATE_90,
                    &reader_stop,
                    started_at,
                    tx,
                    &worker_stderr,
                );
            }
            read_captured_stream(
                stdout,
                codec,
                FLAG_ROTATE_90,
                reader_stop,
                started_at,
                tx,
                None,
            )
        }) {
        Ok(reader) => reader,
        Err(error) => {
            stop.store(true, Ordering::Release);
            drop(input_tx);
            let _ = child.kill();
            let _ = child.wait();
            let _ = writer.join();
            if let Some(handle) = stderr_reader {
                let _ = handle.join();
            }
            return Err(error).context("failed to spawn video encoder reader");
        }
    };
    Ok(EncoderWorker {
        child,
        stop,
        writer,
        reader,
        stderr_reader,
        stderr_buf,
        input_tx,
        frames: rx,
        using_videotoolbox,
    })
}

fn read_captured_stream(
    mut stdout: impl Read,
    codec: CallVideoCodec,
    rotation_flags: u16,
    stop: Arc<AtomicBool>,
    started_at: Instant,
    tx: mpsc::Sender<CapturedVideoFrame>,
    latest_jpeg: Option<Arc<LatestJpegSlot>>,
) {
    let mut buf = Vec::new();
    let mut frames = AviFrameReader::new(MAX_VIDEO_PAYLOAD_BYTES);
    let mut chunk = [0u8; 8192];
    let mut wait_for_keyframe = false;

    while !stop.load(Ordering::Acquire) {
        let n = match stdout.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        let ts = started_at.elapsed().as_micros() as u64;
        match codec {
            CallVideoCodec::Jpeg => {
                buf.extend_from_slice(&chunk[..n]);
                while let Some(frame) = extract_jpeg_frame(&mut buf) {
                    if frame.len() <= MAX_VIDEO_PAYLOAD_BYTES {
                        let captured = CapturedVideoFrame {
                            codec: CallVideoCodec::Jpeg,
                            flags: FLAG_KEYFRAME,
                            timestamp_micros: ts,
                            bytes: frame,
                        };
                        if let Some(slot) = &latest_jpeg {
                            slot.publish(captured);
                        } else {
                            let _ = tx.try_send(captured);
                        }
                    }
                }
            }
            CallVideoCodec::H265 | CallVideoCodec::H264 => {
                frames.push(&chunk[..n]);
                loop {
                    match frames.next_frame() {
                        Ok(Some(AviFrame::Frame(bytes))) => publish_encoded_frame(
                            bytes,
                            codec,
                            rotation_flags,
                            &mut wait_for_keyframe,
                            ts,
                            &tx,
                        ),
                        Ok(Some(AviFrame::TooLarge)) => wait_for_keyframe = true,
                        Ok(None) => break,
                        Err(error) => {
                            debug_call(
                                "video",
                                format_args!("unreadable encoder output: {error:#}"),
                            );
                            return;
                        }
                    }
                }
            }
        }
    }
    if let Some(slot) = &latest_jpeg {
        slot.close();
    }
}

/// `VideoToolbox` gets limited-range pictures; FFmpeg's encoders convert on their own.
fn raw_range(videotoolbox: bool) -> &'static str {
    if videotoolbox {
        ":out_range=tv"
    } else {
        ""
    }
}

/// Wait for a reader whose FFmpeg has been stopped. One stuck inside VideoToolbox is left
/// behind, so that it can't keep a call from ending.
fn join_reader(handle: JoinHandle<()>) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            debug_call("video", format_args!("video reader did not stop"));
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    let _ = handle.join();
}

/// Outgoing bitrate for a negotiated format.
fn encoder_kbps(format: CallVideoFormat) -> u32 {
    format.bitrate_kbps.unwrap_or(350).clamp(120, 1500)
}

#[cfg(not(target_os = "macos"))]
mod videotoolbox {
    use super::CallVideoCodec;

    /// VideoToolbox exists only on macOS.
    pub(super) struct HardwareEncoder;

    impl HardwareEncoder {
        pub(super) fn new(
            _codec: CallVideoCodec,
            _size: (usize, usize),
            _fps: u8,
            _kbps: u32,
            _sink: Box<dyn FnMut(Result<Vec<u8>, i32>) + Send>,
        ) -> Result<Self, String> {
            Err("VideoToolbox: not available on this system".into())
        }

        pub(super) fn encode(&mut self, _i420: &[u8]) -> Result<(), String> {
            Err("VideoToolbox: not available on this system".into())
        }
    }
}

/// Encode FFmpeg's uncompressed pictures with VideoToolbox.
///
/// A failure is added to FFmpeg's own messages, which decide whether the software encoder takes
/// over. Returning closes the frame queue and FFmpeg's output, so FFmpeg exits too.
#[allow(clippy::too_many_arguments)]
fn read_raw_stream(
    mut stdout: impl Read,
    format: CallVideoFormat,
    fps: u8,
    rotation_flags: u16,
    stop: &AtomicBool,
    started_at: Instant,
    tx: mpsc::Sender<CapturedVideoFrame>,
    messages: &Mutex<Vec<u8>>,
) {
    let fail = |error: &str| {
        if let Ok(mut guard) = messages.lock() {
            guard.extend_from_slice(error.as_bytes());
            guard.push(b'\n');
        }
    };
    let failed = Arc::new(Mutex::new(None::<i32>));
    // Pictures encoded since the last result.
    let unanswered = Arc::new(AtomicU32::new(0));
    let mut pictures = Y4mReader::default();
    let mut encoder: Option<videotoolbox::HardwareEncoder> = None;
    let mut chunk = vec![0u8; 64 * 1024];
    while !stop.load(Ordering::Acquire) {
        let n = match stdout.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        pictures.push(&chunk[..n]);
        loop {
            let picture = match pictures.next_picture() {
                Ok(Some(picture)) => picture,
                Ok(None) => break,
                Err(error) => return fail(&format!("VideoToolbox: {error}")),
            };
            let status = failed.lock().ok().and_then(|status| *status);
            if let Some(status) = status {
                return fail(&format!("VideoToolbox: frame not encoded ({status})"));
            }
            if encoder.is_none() {
                let Some(size) = pictures.size() else { break };
                let tx = tx.clone();
                let failed = failed.clone();
                let answered = unanswered.clone();
                let codec = format.codec;
                let mut wait_for_keyframe = false;
                let created = videotoolbox::HardwareEncoder::new(
                    codec,
                    size,
                    fps,
                    encoder_kbps(format),
                    Box::new(move |result| {
                        answered.store(0, Ordering::Release);
                        match result {
                            Ok(bytes) if bytes.len() > MAX_VIDEO_PAYLOAD_BYTES => {
                                wait_for_keyframe = true;
                            }
                            Ok(bytes) => publish_encoded_frame(
                                bytes,
                                codec,
                                rotation_flags,
                                &mut wait_for_keyframe,
                                started_at.elapsed().as_micros() as u64,
                                &tx,
                            ),
                            Err(status) => {
                                if let Ok(mut failed) = failed.lock() {
                                    *failed = Some(status);
                                }
                            }
                        }
                    }),
                );
                match created {
                    Ok(created) => encoder = Some(created),
                    Err(error) => return fail(&error),
                }
            }
            if let Some(encoder) = encoder.as_mut() {
                if let Err(error) = encoder.encode(&picture) {
                    return fail(&error);
                }
                if unanswered.fetch_add(1, Ordering::AcqRel) > MAX_UNANSWERED_PICTURES {
                    return fail("VideoToolbox: no frames came back");
                }
            }
        }
    }
}

/// Extract one complete JPEG image (`SOI .. EOI`), skipping length-prefixed header
/// segments (`APPn`, `DQT`, `DHT`, `COM`, etc.) before `SOS` so embedded thumbnails
/// containing `0xff 0xd9` never split a frame prematurely.
pub fn extract_jpeg_frame(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    loop {
        let Some(start) = buf.windows(2).position(|w| w == [0xff, 0xd8]) else {
            // Retain only a trailing 0xff byte in case SOI straddles a read boundary.
            if buf.len() > 1 {
                let keep = usize::from(*buf.last().unwrap_or(&0) == 0xff);
                let drop_len = buf.len() - keep;
                buf.drain(..drop_len);
            }
            return None;
        };
        if start > 0 {
            buf.drain(..start);
        }
        // Walk marker segments starting after SOI (index 2).
        let mut pos = 2usize;
        let mut in_scan = false;
        let mut frame_end = None;
        let mut invalid = false;

        while pos < buf.len() {
            if !in_scan {
                if buf[pos] != 0xff {
                    invalid = true;
                    break;
                }
                while pos < buf.len() && buf[pos] == 0xff {
                    pos += 1;
                }
                if pos >= buf.len() {
                    break;
                }
                let marker = buf[pos];
                pos += 1;
                if marker == 0xd9 {
                    frame_end = Some(pos);
                    break;
                }
                if marker == 0x00 || marker == 0x01 || (0xd0..=0xd8).contains(&marker) {
                    continue;
                }
                if pos + 2 > buf.len() {
                    break;
                }
                let seg_len = usize::from(u16::from_be_bytes([buf[pos], buf[pos + 1]]));
                if seg_len < 2 {
                    invalid = true;
                    break;
                }
                if pos + seg_len > buf.len() {
                    break;
                }
                pos += seg_len;
                if marker == 0xda {
                    in_scan = true;
                }
            } else {
                // Inside entropy-coded scan: 0xff 0x00 is byte-stuffed, 0xff 0xd0..0xd7 are RSTn.
                let Some(rel) = buf[pos..].iter().position(|&b| b == 0xff) else {
                    break;
                };
                pos += rel;
                while pos < buf.len() && buf[pos] == 0xff {
                    pos += 1;
                }
                if pos >= buf.len() {
                    break;
                }
                let marker = buf[pos];
                pos += 1;
                if marker == 0x00 || (0xd0..=0xd7).contains(&marker) {
                    continue;
                }
                if marker == 0xd9 {
                    frame_end = Some(pos);
                    break;
                }
                // Another marker ended the scan (e.g. multi-scan progressive JPEG); resume marker parsing.
                in_scan = false;
                if marker != 0x01 && marker != 0xd8 {
                    if pos + 2 > buf.len() {
                        break;
                    }
                    let seg_len = usize::from(u16::from_be_bytes([buf[pos], buf[pos + 1]]));
                    if seg_len < 2 {
                        invalid = true;
                        break;
                    }
                    if pos + seg_len > buf.len() {
                        break;
                    }
                    pos += seg_len;
                    if marker == 0xda {
                        in_scan = true;
                    }
                }
            }
        }

        if let Some(end) = frame_end {
            return Some(buf.drain(..end).collect());
        }
        if invalid {
            buf.drain(..2);
            continue;
        }
        if buf.len() > MAX_CAPTURE_BUFFER_BYTES {
            buf.clear();
        }
        return None;
    }
}

fn split_start_codes(data: &[u8]) -> Vec<(usize, usize, usize)> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                starts.push((i, 3));
                i += 3;
                continue;
            }
            if i + 4 <= data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    let mut nalus = Vec::with_capacity(starts.len());
    for idx in 0..starts.len() {
        let (start, sc_len) = starts[idx];
        let end = starts.get(idx + 1).map_or(data.len(), |(next, _)| *next);
        if end > start + sc_len {
            nalus.push((start, end, sc_len));
        }
    }
    nalus
}

/// Queue one complete Annex-B frame, marking keyframes and parameter sets. After a frame is
/// lost, nothing is queued until a keyframe with parameter sets.
fn publish_encoded_frame(
    bytes: Vec<u8>,
    codec: CallVideoCodec,
    rotation_flags: u16,
    wait_for_keyframe: &mut bool,
    timestamp_micros: u64,
    tx: &mpsc::Sender<CapturedVideoFrame>,
) {
    let mut flags = rotation_flags;
    for (start, _, sc_len) in split_start_codes(&bytes) {
        let header = bytes[start + sc_len];
        let (is_param, is_idr) = match codec {
            CallVideoCodec::H265 => {
                let t = (header >> 1) & 0x3f;
                (matches!(t, 32..=34), matches!(t, 16..=21))
            }
            CallVideoCodec::H264 => {
                let t = header & 0x1f;
                (matches!(t, 7 | 8), t == 5)
            }
            CallVideoCodec::Jpeg => (false, true),
        };
        if is_param {
            flags |= FLAG_CODEC_CONFIG;
        }
        if is_idr {
            flags |= FLAG_KEYFRAME;
        }
    }
    let is_idr_with_config =
        flags & (FLAG_KEYFRAME | FLAG_CODEC_CONFIG) == (FLAG_KEYFRAME | FLAG_CODEC_CONFIG);
    if *wait_for_keyframe && !is_idr_with_config {
        return;
    }
    *wait_for_keyframe = tx
        .try_send(CapturedVideoFrame {
            codec,
            flags,
            timestamp_micros,
            bytes,
        })
        .is_err();
}

/// Decoded RGB24 frame for clients that render raw pixels (such as the CLI).
#[derive(Clone, Debug)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Raw JPEG frame with display rotation metadata for zero-re-encode WebView rendering.
#[derive(Clone, Debug)]
pub struct RawVideoFrame {
    pub track_id: u32,
    pub generation: u32,
    pub participant_id: Option<String>,
    pub rotation_degrees: u16,
    pub jpeg: Vec<u8>,
}

struct DecodeJob {
    track_id: u32,
    generation: u32,
    rotation_degrees: u16,
    jpeg: Vec<u8>,
}

struct DecodeMailboxState {
    order: VecDeque<u32>,
    pending: BTreeMap<u32, DecodeJob>,
    closed: bool,
}

/// Per-track latest-frame mailbox: incoming JPEGs always overwrite any older
/// unstarted JPEG for the same track without dropping burst arrivals or starving
/// other conference participants.
pub struct DecodeMailbox {
    state: Mutex<DecodeMailboxState>,
    ready: Condvar,
}

impl Default for DecodeMailbox {
    fn default() -> Self {
        Self::new()
    }
}

impl DecodeMailbox {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(DecodeMailboxState {
                order: VecDeque::new(),
                pending: BTreeMap::new(),
                closed: false,
            }),
            ready: Condvar::new(),
        }
    }

    fn push(&self, job: DecodeJob) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        if guard.closed {
            return false;
        }
        let track_id = job.track_id;
        if guard.pending.insert(track_id, job).is_none() {
            guard.order.push_back(track_id);
        }
        self.ready.notify_one();
        true
    }

    fn pop_blocking(&self) -> Option<DecodeJob> {
        let mut guard = self.state.lock().ok()?;
        loop {
            if let Some(track_id) = guard.order.pop_front() {
                if let Some(job) = guard.pending.remove(&track_id) {
                    return Some(job);
                }
            }
            if guard.closed {
                return None;
            }
            guard = self.ready.wait(guard).ok()?;
        }
    }

    pub fn close(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.closed = true;
            guard.pending.clear();
            guard.order.clear();
        }
        self.ready.notify_all();
    }
}

struct DecodedJob {
    track_id: u32,
    generation: u32,
    frame: DecodedFrame,
}

/// Active remote video stream metadata and latest decoded frame (when RGB decoding is enabled).
pub struct RemoteVideoTrack {
    pub track: CallTrack,
    pub label: String,
    pub active: bool,
    pub frame: Option<DecodedFrame>,
    pub frames_received: u64,
}

fn clean_peer_label(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect()
}

/// Tracks active remote video streams with generation and retirement fencing.
///
/// Construct with [`ReceiveVideo::new`] to decode incoming JPEGs into rotated
/// RGB24 frames on a background thread (for terminal rendering), or
/// [`ReceiveVideo::new_passthrough`] to forward validated raw JPEG frames and
/// rotation degrees straight to a WebView without CPU decoding.
pub struct ReceiveVideo {
    tracks: BTreeMap<u32, RemoteVideoTrack>,
    retired: BTreeMap<u32, u32>,
    peer_label: Option<String>,
    peer_camera_off: bool,
    decode_rgb: bool,
    mailbox: Arc<DecodeMailbox>,
    decoded_latest: Option<Arc<Mutex<BTreeMap<u32, DecodedJob>>>>,
    decoder: Option<JoinHandle<()>>,
    raw_pending: BTreeMap<u32, RawVideoFrame>,
    raw_order: VecDeque<u32>,
}

impl ReceiveVideo {
    pub fn new(tracks: Vec<CallTrack>) -> Self {
        let mailbox = Arc::new(DecodeMailbox::new());
        let worker_mailbox = mailbox.clone();
        let decoded_latest = Arc::new(Mutex::new(BTreeMap::<u32, DecodedJob>::new()));
        let worker_decoded = decoded_latest.clone();
        let decoder = thread::Builder::new()
            .name("wx-call-video-dec".into())
            .spawn(move || {
                while let Some(job) = worker_mailbox.pop_blocking() {
                    let mut reader = image::ImageReader::with_format(
                        std::io::Cursor::new(&job.jpeg),
                        image::ImageFormat::Jpeg,
                    );
                    let mut limits = image::Limits::default();
                    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
                    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
                    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
                    reader.limits(limits);
                    let img = match reader.decode() {
                        Ok(img) => img,
                        Err(error) => {
                            crate::transport::debug_call(
                                "video",
                                format_args!(
                                    "dropped undecodable JPEG track={} bytes={}: {error}",
                                    job.track_id,
                                    job.jpeg.len()
                                ),
                            );
                            continue;
                        }
                    };
                    let img = match job.rotation_degrees {
                        90 => img.rotate90(),
                        180 => img.rotate180(),
                        270 => img.rotate270(),
                        _ => img,
                    };
                    let rgb = img.to_rgb8();
                    let (width, height) = rgb.dimensions();
                    if width == 0 || height == 0 {
                        continue;
                    }
                    if let Ok(mut guard) = worker_decoded.lock() {
                        guard.insert(
                            job.track_id,
                            DecodedJob {
                                track_id: job.track_id,
                                generation: job.generation,
                                frame: DecodedFrame {
                                    width,
                                    height,
                                    rgb: rgb.into_raw(),
                                },
                            },
                        );
                    }
                }
            })
            .ok();
        let mut value = Self {
            tracks: BTreeMap::new(),
            retired: BTreeMap::new(),
            peer_label: None,
            peer_camera_off: false,
            decode_rgb: true,
            mailbox,
            decoded_latest: Some(decoded_latest),
            decoder,
            raw_pending: BTreeMap::new(),
            raw_order: VecDeque::new(),
        };
        for track in tracks {
            if track.is_video() && track.direction() == CallTrackDirection::Receive {
                value.upsert_track(track);
            }
        }
        value
    }

    pub fn new_passthrough(tracks: Vec<CallTrack>) -> Self {
        let mut value = Self {
            tracks: BTreeMap::new(),
            retired: BTreeMap::new(),
            peer_label: None,
            peer_camera_off: false,
            decode_rgb: false,
            mailbox: Arc::new(DecodeMailbox::new()),
            decoded_latest: None,
            decoder: None,
            raw_pending: BTreeMap::new(),
            raw_order: VecDeque::new(),
        };
        for track in tracks {
            if track.is_video() && track.direction() == CallTrackDirection::Receive {
                value.upsert_track(track);
            }
        }
        value
    }

    pub fn upsert_track(&mut self, track: CallTrack) {
        if !track.is_video() || track.direction() != CallTrackDirection::Receive {
            return;
        }
        let track_id = track.id();
        let generation = track.generation();
        if self
            .retired
            .get(&track_id)
            .is_some_and(|old| generation <= *old)
        {
            return;
        }
        let active = match &track {
            CallTrack::Video { active, .. } => *active,
            CallTrack::Audio { .. } => false,
        };
        if let Some(existing) = self.tracks.get_mut(&track_id) {
            if generation < existing.track.generation() {
                return;
            }
            if generation > existing.track.generation() {
                existing.frame = None;
                self.raw_pending.remove(&track_id);
                self.raw_order.retain(|id| *id != track_id);
            }
            existing.track = track;
            existing.active = active;
            return;
        }
        let label = track
            .participant_id()
            .map(|id| clean_peer_label(id, 32))
            .or_else(|| self.peer_label.clone())
            .unwrap_or_else(|| "Peer".into());
        self.tracks.insert(
            track_id,
            RemoteVideoTrack {
                track,
                label,
                active,
                frame: None,
                frames_received: 0,
            },
        );
    }

    pub fn event(&mut self, event: &CallEvent, call_id: &str) -> bool {
        match event {
            CallEvent::TrackAdded { call_id: id, track }
            | CallEvent::TrackUpdated { call_id: id, track }
                if id == call_id
                    && track.is_video()
                    && track.direction() == CallTrackDirection::Receive =>
            {
                self.upsert_track(track.clone());
                true
            }
            CallEvent::TrackRemoved {
                call_id: id,
                track_id,
                generation,
                ..
            } if id == call_id => {
                if self.retired.len() < 256 || self.retired.contains_key(track_id) {
                    self.retired
                        .entry(*track_id)
                        .and_modify(|old| *old = (*old).max(*generation))
                        .or_insert(*generation);
                }
                if self
                    .tracks
                    .get(track_id)
                    .is_some_and(|entry| entry.track.generation() <= *generation)
                {
                    self.tracks.remove(track_id);
                    self.raw_pending.remove(track_id);
                    self.raw_order.retain(|id| id != track_id);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    pub fn roster(&mut self, call: &CallView) {
        if let Some(control) = call.controls.iter().find_map(|entry| match entry.control {
            CallControl::Camera { enabled } => Some((&entry.participant_id, enabled)),
            _ => None,
        }) {
            self.peer_label = Some(clean_peer_label(control.0, 32));
            self.peer_camera_off = !control.1;
        } else if let Some(first) = call.controls.first() {
            self.peer_label = Some(clean_peer_label(&first.participant_id, 32));
        }

        for entry in self.tracks.values_mut() {
            if let Some(pid) = entry.track.participant_id() {
                if let Some(participant) =
                    call.participants.iter().find(|p| p.participant_id == pid)
                {
                    entry.label = clean_peer_label(&participant.contact_id, 32);
                    if let Some(cam) = participant.camera_enabled {
                        entry.active = cam;
                    }
                }
            } else if let Some(peer) = &self.peer_label {
                entry.label = peer.clone();
            }
        }
    }

    pub fn set_peer_label(&mut self, label: &str) {
        let cleaned = clean_peer_label(label, 32);
        if cleaned.is_empty() {
            return;
        }
        self.peer_label = Some(cleaned.clone());
        for entry in self.tracks.values_mut() {
            if entry.track.participant_id().is_none() {
                entry.label = cleaned.clone();
            }
        }
    }

    /// Non-blocking handoff of an incoming JPEG frame.
    pub fn binary_frame(&mut self, wire: &WireMediaFrame<'_>) -> bool {
        if wire.kind != MediaPayloadKind::Jpeg {
            return false;
        }
        let track_id = wire.header.track_id;
        let generation = wire.header.generation;
        if self
            .retired
            .get(&track_id)
            .is_some_and(|old| generation <= *old)
        {
            return false;
        }
        let Some(entry) = self.tracks.get_mut(&track_id) else {
            return false;
        };
        if generation != entry.track.generation() {
            return false;
        }
        if self.decode_rgb {
            return self.mailbox.push(DecodeJob {
                track_id,
                generation,
                rotation_degrees: wire.rotation_degrees(),
                jpeg: wire.payload().to_vec(),
            });
        }
        entry.active = true;
        entry.frames_received = entry.frames_received.saturating_add(1);
        let participant_id = entry.track.participant_id().map(str::to_owned);
        if participant_id.is_none() {
            self.peer_camera_off = false;
        }
        let frame = RawVideoFrame {
            track_id,
            generation,
            participant_id,
            rotation_degrees: wire.rotation_degrees(),
            jpeg: wire.payload().to_vec(),
        };
        if self.raw_pending.insert(track_id, frame).is_none() {
            self.raw_order.push_back(track_id);
        }
        true
    }

    /// Drain frames completed by the background JPEG decoder (RGB mode).
    pub fn poll_decoded(&mut self) -> bool {
        !self.poll_decoded_ids().is_empty()
    }

    /// Drain frames completed by the background JPEG decoder and return the track
    /// IDs that received a newly decoded frame.
    pub fn poll_decoded_ids(&mut self) -> Vec<u32> {
        let Some(latest) = &self.decoded_latest else {
            return Vec::new();
        };
        let pending = match latest.lock() {
            Ok(mut guard) => std::mem::take(&mut *guard),
            Err(_) => return Vec::new(),
        };
        let mut updated = Vec::new();
        for (_, done) in pending {
            if self
                .retired
                .get(&done.track_id)
                .is_some_and(|old| done.generation <= *old)
            {
                continue;
            }
            let Some(entry) = self.tracks.get_mut(&done.track_id) else {
                continue;
            };
            if done.generation != entry.track.generation() {
                continue;
            }
            entry.frame = Some(done.frame);
            entry.active = true;
            entry.frames_received = entry.frames_received.saturating_add(1);
            if entry.track.participant_id().is_none() {
                self.peer_camera_off = false;
            }
            updated.push(done.track_id);
        }
        updated
    }

    /// Drain pending latest-per-track raw JPEG frames (passthrough mode).
    pub fn drain_raw_frames(&mut self) -> Vec<RawVideoFrame> {
        let mut frames = Vec::with_capacity(self.raw_pending.len());
        while let Some(track_id) = self.raw_order.pop_front() {
            if let Some(frame) = self.raw_pending.remove(&track_id) {
                frames.push(frame);
            }
        }
        frames
    }

    pub fn tracks(&self) -> &BTreeMap<u32, RemoteVideoTrack> {
        &self.tracks
    }

    pub fn peer_camera_off(&self) -> bool {
        self.peer_camera_off
    }

    pub fn has_visible_video(&self) -> bool {
        !self.tracks.is_empty()
    }

    pub fn active_track_count(&self) -> usize {
        self.tracks.values().filter(|entry| entry.active).count()
    }
}

impl Drop for ReceiveVideo {
    fn drop(&mut self) {
        self.mailbox.close();
        if let Some(handle) = self.decoder.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_call_contracts::pcm_envelope::{encode_video, MediaHeader, FLAG_ROTATE_90};

    #[test]
    fn parses_macos_avfoundation_cameras_and_skips_screens_and_audio() {
        let sample = "\
[AVFoundation indev @ 0x1234] AVFoundation video devices:
[AVFoundation indev @ 0x1234] [0] FaceTime HD Camera
[AVFoundation indev @ 0x1234] [1] Desk View Camera
[AVFoundation indev @ 0x1234] [2] Capture screen 0
[AVFoundation indev @ 0x1234] AVFoundation audio devices:
[AVFoundation indev @ 0x1234] [0] MacBook Pro Microphone
";
        let cameras = parse_avfoundation_cameras(sample);
        assert_eq!(
            cameras,
            vec![
                CameraDevice {
                    id: "0".into(),
                    name: "FaceTime HD Camera".into(),
                    is_default: true,
                },
                CameraDevice {
                    id: "1".into(),
                    name: "Desk View Camera".into(),
                    is_default: false,
                },
            ]
        );
    }

    #[test]
    fn parses_windows_dshow_modern_and_legacy_video_devices() {
        let modern = "\
[dshow @ 0x1234] \"Integrated Webcam\" (video)
[dshow @ 0x1234]   Alternative name \"@device_pnp_\\\\?\\usb#vid_046d\"
[dshow @ 0x1234] \"USB Capture Cam\" (video)
[dshow @ 0x1234] \"Microphone Array\" (audio)
";
        assert_eq!(
            parse_dshow_cameras(modern),
            vec![
                CameraDevice {
                    id: "Integrated Webcam".into(),
                    name: "Integrated Webcam".into(),
                    is_default: true,
                },
                CameraDevice {
                    id: "USB Capture Cam".into(),
                    name: "USB Capture Cam".into(),
                    is_default: false,
                },
            ]
        );

        let legacy = "\
[dshow @ 0x1234] DirectShow video devices (some may be both video and audio devices)
[dshow @ 0x1234]  \"HD Pro Webcam C920\"
[dshow @ 0x1234]     Alternative name \"@device_pnp_xyz\"
[dshow @ 0x1234] DirectShow audio devices
[dshow @ 0x1234]  \"Headset Microphone\"
";
        assert_eq!(
            parse_dshow_cameras(legacy),
            vec![CameraDevice {
                id: "HD Pro Webcam C920".into(),
                name: "HD Pro Webcam C920".into(),
                is_default: true,
            }]
        );
    }

    #[test]
    fn passthrough_receive_video_keeps_latest_jpeg_per_track_with_rotation() {
        let track = CallTrack::Video {
            id: 65_538,
            generation: 1,
            direction: CallTrackDirection::Receive,
            format: CallVideoFormat {
                codec: CallVideoCodec::Jpeg,
                mode: CallVideoMode::Transcoded,
                max_width: 640,
                max_height: 480,
                max_fps: 15,
                bitrate_kbps: None,
            },
            participant_id: Some("peer-1".into()),
            active: true,
        };
        let mut rx = ReceiveVideo::new_passthrough(vec![track]);
        let f1 = encode_video(
            MediaPayloadKind::Jpeg,
            FLAG_KEYFRAME,
            MediaHeader {
                track_id: 65_538,
                generation: 1,
                sequence: 0,
                timestamp_micros: 0,
            },
            &[0xff, 0xd8, 0x01, 0xff, 0xd9],
        )
        .unwrap();
        let f2 = encode_video(
            MediaPayloadKind::Jpeg,
            FLAG_KEYFRAME | FLAG_ROTATE_90,
            MediaHeader {
                track_id: 65_538,
                generation: 1,
                sequence: 1,
                timestamp_micros: 66_000,
            },
            &[0xff, 0xd8, 0x02, 0xff, 0xd9],
        )
        .unwrap();
        assert!(rx.binary_frame(&WireMediaFrame::decode(&f1).unwrap()));
        assert!(rx.binary_frame(&WireMediaFrame::decode(&f2).unwrap()));
        let drained = rx.drain_raw_frames();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].rotation_degrees, 90);
        assert_eq!(drained[0].jpeg, vec![0xff, 0xd8, 0x02, 0xff, 0xd9]);
        assert_eq!(drained[0].participant_id.as_deref(), Some("peer-1"));
    }

    #[test]
    fn extract_jpeg_frame_ignores_embedded_eoi_in_app1_and_bounds_garbage() {
        let mut garbage = vec![0x11u8; 4096];
        garbage.push(0xff);
        assert!(extract_jpeg_frame(&mut garbage).is_none());
        assert_eq!(garbage, vec![0xff]);

        // JPEG with APP1 segment containing an embedded thumbnail EOI (0xff 0xd9),
        // followed by SOS (0xff 0xda) with byte-stuffed 0xff 0x00 and the real EOI.
        let mut frame = vec![
            0xff, 0xd8, // SOI
            0xff, 0xe1, 0x00, 0x08, // APP1, length 8 (2 len + 6 payload)
            0xff, 0xd8, 0x12, 0x34, 0xff, 0xd9, // embedded thumbnail with EOI
            0xff, 0xda, 0x00, 0x04, 0x01, 0x02, // SOS header (length 4)
            0xaa, 0xff, 0x00, 0xbb, // scan data with stuffed 0xff 0x00
            0xff, 0xd9, // real EOI
        ];
        let expected = frame.clone();
        frame.extend_from_slice(&[0xff, 0xd8, 0x01]); // trailing start of next frame
        let extracted = extract_jpeg_frame(&mut frame).unwrap();
        assert_eq!(extracted, expected);
        assert_eq!(frame, vec![0xff, 0xd8, 0x01]);
    }

    #[test]
    fn encoded_frames_wait_for_idr_with_config_after_channel_backpressure() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut wait_for_kf = false;
        let mut send = |bytes: &[u8]| {
            publish_encoded_frame(
                bytes.to_vec(),
                CallVideoCodec::H264,
                FLAG_ROTATE_90,
                &mut wait_for_kf,
                100,
                &tx,
            );
            wait_for_kf
        };
        let idr = [0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x65, 0x88];
        assert!(!send(&idr));
        // The queue holds one frame, so the next one is lost.
        assert!(send(&[0, 0, 0, 1, 0x41, 0x01]));
        let first = rx.try_recv().unwrap();
        assert_eq!(
            first.flags,
            FLAG_KEYFRAME | FLAG_CODEC_CONFIG | FLAG_ROTATE_90
        );
        // There is room again, but this frame depends on the lost one.
        assert!(send(&[0, 0, 0, 1, 0x41, 0x02]));
        assert!(rx.try_recv().is_err());
        assert!(!send(&idr));
        assert_eq!(rx.try_recv().unwrap().bytes, idr);
        assert!(!send(&[0, 0, 0, 1, 0x41, 0x03]));
        assert_eq!(rx.try_recv().unwrap().flags, FLAG_ROTATE_90);
    }

    #[test]
    fn camera_source_parse_accepts_synthetic_patterns_and_rejects_filter_injection() {
        assert_eq!(CameraSource::parse("smpte").unwrap(), CameraSource::Smpte);
        assert_eq!(
            CameraSource::parse("color:red").unwrap(),
            CameraSource::Color("red".into())
        );
        assert_eq!(
            CameraSource::parse("color:#00ff00@0.5").unwrap(),
            CameraSource::Color("#00ff00@0.5".into())
        );
        for bad in [
            "color:",
            "color:red:duration=1",
            "color:red,testsrc",
            "color:-x",
            "color:red;echo",
            &format!("color:{}", "a".repeat(33)),
        ] {
            assert!(
                CameraSource::parse(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[cfg(unix)]
    struct TempFakeFfmpeg {
        dir: PathBuf,
        bin: PathBuf,
    }

    #[cfg(unix)]
    impl TempFakeFfmpeg {
        fn new(name: &str, script: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!(
                "wx-video-test-{}-{}-{}",
                std::process::id(),
                name,
                Instant::now().elapsed().as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let bin = dir.join("ffmpeg");
            std::fs::write(&bin, script).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            Self { dir, bin }
        }
    }

    #[cfg(unix)]
    impl Drop for TempFakeFfmpeg {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn videotoolbox_startup_failure_falls_back_to_software_and_latches() {
        let fake = TempFakeFfmpeg::new(
            "vt-fallback",
            r#"#!/bin/sh
if [ "$1" = "-hide_banner" ] && [ "$2" = "-encoders" ]; then
  printf ' V..... h264_videotoolbox\n V..... hevc_videotoolbox\n V..... libx264\n V..... libx265\n V..... mjpeg\n'
  exit 0
fi
args="$*"
case "$args" in
  *"yuv4mpegpipe"*)
    echo "Error while opening encoder h264_videotoolbox: session failed" >&2
    exit 1
    ;;
  *"libx264"*)
    printf 'LIST\000\000\000\000movi00dc\014\000\000\000\000\000\000\001\147\102\000\000\000\001\145\210'
    exec sleep 2
    ;;
esac
exit 1
"#,
        );
        let format = CallVideoFormat {
            codec: CallVideoCodec::H264,
            mode: CallVideoMode::Passthrough,
            max_width: 320,
            max_height: 240,
            max_fps: 15,
            bitrate_kbps: Some(350),
        };
        let caps = client_video_capabilities_inner(true, Some(&fake.bin), None, true).unwrap();
        assert_eq!(caps.max_fps, Some(15));
        assert!(caps.send_codecs.contains(&CallVideoCodec::H264));

        let mut capture =
            LocalVideoCapture::start_inner(&CameraSource::Test, format, Some(&fake.bin), true)
                .unwrap();
        assert!(capture.using_videotoolbox);

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut received = None;
        while Instant::now() < deadline {
            if let Some(frame) = capture.try_recv() {
                received = Some(frame);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let frame = received.expect("expected software fallback frame after VideoToolbox exit");
        assert_eq!(frame.codec, CallVideoCodec::H264);
        assert_eq!(
            frame.flags,
            FLAG_KEYFRAME | FLAG_CODEC_CONFIG | FLAG_ROTATE_90
        );
        assert!(!capture.using_videotoolbox);
        assert!(is_videotoolbox_failed(&fake.bin, CallVideoCodec::H264));

        // Subsequent capture starts directly on software without retrying VideoToolbox.
        let second =
            LocalVideoCapture::start_inner(&CameraSource::Test, format, Some(&fake.bin), true)
                .unwrap();
        assert!(!second.using_videotoolbox);
    }

    #[cfg(unix)]
    #[test]
    fn videotoolbox_only_encoder_failure_stops_advertising_failed_codec() {
        let fake = TempFakeFfmpeg::new(
            "vt-only-fail",
            r#"#!/bin/sh
if [ "$1" = "-hide_banner" ] && [ "$2" = "-encoders" ]; then
  printf ' V..... hevc_videotoolbox\n V..... mjpeg\n'
  exit 0
fi
case "$*" in
  *"yuv4mpegpipe"*)
    echo "Unrecognized option 'prio_speed'." >&2
    exit 1
    ;;
esac
exit 1
"#,
        );
        let before = client_video_capabilities_inner(true, Some(&fake.bin), None, true).unwrap();
        assert_eq!(
            before.send_codecs,
            vec![CallVideoCodec::H265, CallVideoCodec::Jpeg]
        );
        let format = CallVideoFormat {
            codec: CallVideoCodec::H265,
            mode: CallVideoMode::Passthrough,
            max_width: 320,
            max_height: 240,
            max_fps: 15,
            bitrate_kbps: Some(350),
        };
        let mut capture =
            LocalVideoCapture::start_inner(&CameraSource::Test, format, Some(&fake.bin), true)
                .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !is_videotoolbox_failed(&fake.bin, CallVideoCodec::H265)
        {
            let _ = capture.try_recv();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(is_videotoolbox_failed(&fake.bin, CallVideoCodec::H265));
        let after = client_video_capabilities_inner(true, Some(&fake.bin), None, true).unwrap();
        assert_eq!(after.send_codecs, vec![CallVideoCodec::Jpeg]);

        // Re-starting H.265 on this VideoToolbox-only FFmpeg must fail cleanly rather
        // than spawning a nonexistent libx265 encoder.
        assert!(
            LocalVideoCapture::start_inner(&CameraSource::Test, format, Some(&fake.bin), true)
                .is_err()
        );
        assert!(capture.request_keyframe().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn input_failure_does_not_fallback_to_software_or_latch_videotoolbox_failed() {
        let fake = TempFakeFfmpeg::new(
            "vt-input-fail",
            r#"#!/bin/sh
if [ "$1" = "-hide_banner" ] && [ "$2" = "-encoders" ]; then
  printf ' V..... h264_videotoolbox\n V..... libx264\n V..... mjpeg\n'
  exit 0
fi
case "$*" in
  *"yuv4mpegpipe"*)
    echo "avfoundation: camera device busy" >&2
    exit 1
    ;;
  *"libx264"*)
    printf 'LIST\000\000\000\000movi00dc\014\000\000\000\000\000\000\001\147\102\000\000\000\001\145\210'
    exec sleep 2
    ;;
esac
exit 1
"#,
        );
        let format = CallVideoFormat {
            codec: CallVideoCodec::H264,
            mode: CallVideoMode::Passthrough,
            max_width: 320,
            max_height: 240,
            max_fps: 15,
            bitrate_kbps: Some(350),
        };
        let mut capture =
            LocalVideoCapture::start_inner(&CameraSource::Test, format, Some(&fake.bin), true)
                .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && capture.using_videotoolbox {
            assert!(
                capture.try_recv().is_none(),
                "input error must not trigger software fallback"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!capture.using_videotoolbox);
        assert!(capture.allow_videotoolbox);
        assert!(
            !is_videotoolbox_failed(&fake.bin, CallVideoCodec::H264),
            "camera input failures must not permanently disable VideoToolbox"
        );
    }

    #[cfg(unix)]
    #[test]
    fn camera_cache_reuses_recent_entries_and_fresh_bypasses_cache() {
        let fake = TempFakeFfmpeg::new("cam-cache", "#!/bin/sh\nexit 0\n");
        let cached_entry = vec![CameraDevice {
            id: "cached-0".into(),
            name: "Cached Camera".into(),
            is_default: true,
        }];
        {
            let mut cache = CAMERAS.get_or_init(CameraCache::default).lock().unwrap();
            cache.insert(fake.bin.clone(), (Instant::now(), cached_entry.clone()));
        }
        assert_eq!(list_cameras_with_ffmpeg(Some(&fake.bin)), cached_entry);
        let fresh = list_cameras_fresh_with_ffmpeg(Some(&fake.bin));
        assert_ne!(
            fresh, cached_entry,
            "fresh listing must bypass pre-populated cache entry"
        );
        assert_eq!(
            list_cameras_with_ffmpeg(Some(&fake.bin)),
            fresh,
            "fresh listing must refresh the cache"
        );
    }

    #[test]
    fn frames_after_a_stall_keep_increasing_times() {
        let Some(ffmpeg) = find_ffmpeg(None) else {
            return;
        };
        // A 30 fps camera that stalls, then delivers frames in pairs with the same time.
        let output = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=64x64:rate=30:duration=3")
            .arg("-vf")
            .arg(format!(
                "settb=1/30,setpts='if(lt(N,10),N,N+20-mod(N,2))',{}",
                frame_rate_filter(15)
            ))
            .args([frame_sync_option(&ffmpeg), "passthrough"])
            .args(["-c:v", "rawvideo", "-f", "framecrc", "pipe:1"])
            .output()
            .unwrap();
        let times: Vec<i64> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.split(',').nth(2).unwrap().trim().parse().unwrap())
            .collect();
        assert!(times.len() > 30, "{times:?}");
        assert!(times.windows(2).all(|pair| pair[0] < pair[1]), "{times:?}");
    }

    #[test]
    fn raw_stream_failures_join_the_messages_that_choose_the_fallback() {
        let format = CallVideoFormat {
            codec: CallVideoCodec::H264,
            mode: CallVideoMode::Passthrough,
            max_width: 320,
            max_height: 240,
            max_fps: 15,
            bitrate_kbps: None,
        };
        let run = |stream: &[u8]| {
            let (tx, mut rx) = mpsc::channel(4);
            let messages = Mutex::new(Vec::new());
            read_raw_stream(
                stream,
                format,
                15,
                0,
                &AtomicBool::new(false),
                Instant::now(),
                tx,
                &messages,
            );
            assert!(matches!(
                rx.try_recv(),
                Err(mpsc::error::TryRecvError::Disconnected)
            ));
            String::from_utf8(messages.into_inner().unwrap()).unwrap()
        };
        assert!(run(b"not raw video\n").contains("raw video header"));
        // FFmpeg's own message explains an early end.
        assert_eq!(run(b"YUV4MPEG2 W4 H2 C420jpeg\nFRAME\n"), "");
        #[cfg(not(target_os = "macos"))]
        assert!(stderr_suggests_encoder_failure(&run(
            b"YUV4MPEG2 W4 H2 C420jpeg\nFRAME\nabcdefghijkl"
        )));
    }

    /// Each image is sent only after the frame before it came out, so a frame held until the
    /// next one arrives fails here.
    #[test]
    fn wire_encoder_returns_each_frame_before_the_next_image() {
        let Some(ffmpeg) = find_ffmpeg(None) else {
            return;
        };
        let caps = probe_ffmpeg_capabilities(Some(&ffmpeg));
        for codec in [CallVideoCodec::H265, CallVideoCodec::H264] {
            if !has_software_encoder(&caps, codec) {
                continue;
            }
            let format = CallVideoFormat {
                codec,
                mode: CallVideoMode::Passthrough,
                max_width: 320,
                max_height: 240,
                max_fps: 15,
                bitrate_kbps: Some(300),
            };
            let mut worker = spawn_video_encoder(&ffmpeg, format, Instant::now(), false).unwrap();
            for i in 0..6u8 {
                let mut jpeg = Vec::new();
                image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
                    .encode_image(&image::RgbImage::from_pixel(
                        320,
                        240,
                        image::Rgb([i * 30, 90, 120]),
                    ))
                    .unwrap();
                worker.input_tx.send(jpeg).unwrap();
                let deadline = Instant::now() + Duration::from_secs(10);
                let frame = loop {
                    if let Ok(frame) = worker.frames.try_recv() {
                        break frame;
                    }
                    assert!(Instant::now() < deadline, "{codec:?} held back frame {i}");
                    thread::sleep(Duration::from_millis(2));
                };
                if i == 0 {
                    assert_eq!(
                        frame.flags,
                        FLAG_KEYFRAME | FLAG_CODEC_CONFIG | FLAG_ROTATE_90
                    );
                }
                // Stay within the frame rate limit.
                thread::sleep(Duration::from_millis(80));
            }
            worker.stop.store(true, Ordering::Release);
            drop(worker.input_tx);
            let _ = worker.child.kill();
            let _ = worker.child.wait();
            let _ = worker.writer.join();
            let _ = worker.reader.join();
        }
    }

    #[test]
    fn frame_rate_filter_limits_every_camera_rate() {
        let Some(ffmpeg) = find_ffmpeg(None) else {
            return;
        };
        for camera_fps in [10, 15, 20, 24, 25, 30, 60] {
            let output = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
                .arg(format!("testsrc2=size=64x64:rate={camera_fps}:duration=4"))
                .args(["-vf", &frame_rate_filter(15)])
                // A variable-rate format adds and drops no frames of its own.
                .args(["-c:v", "rawvideo", "-f", "framecrc", "pipe:1"])
                .output()
                .unwrap();
            assert!(output.status.success());
            let frames = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.starts_with('#'))
                .count();
            let expected: usize = 4 * camera_fps.min(15);
            assert!(
                frames.abs_diff(expected) <= 1,
                "{camera_fps} fps camera gave {frames} frames"
            );
        }
    }

    #[test]
    fn split_camera_capture_streams_self_view_and_switches_codecs_without_reopening_camera() {
        let Some(ffmpeg) = find_ffmpeg(None) else {
            return;
        };
        let caps = probe_ffmpeg_capabilities(Some(&ffmpeg));
        let mut capture =
            LocalCameraCapture::start(&CameraSource::Test, 320, 240, 15, Some(&ffmpeg)).unwrap();
        let stage1_pid = capture.stage1_pid().expect("Stage 1 PID should be present");

        // Self-view JPEG flows before any wire encoder is attached.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut preview_jpeg = None;
        while Instant::now() < deadline && preview_jpeg.is_none() {
            assert!(
                capture.try_recv_encoded().is_none(),
                "no wire frames should be emitted before attach_encoder"
            );
            preview_jpeg = capture.try_recv_self_view();
            thread::sleep(Duration::from_millis(20));
        }
        let preview_jpeg = preview_jpeg.expect("Stage 1 should produce self-view JPEG");
        assert!(preview_jpeg.starts_with(&[0xFF, 0xD8]));
        assert!(preview_jpeg.ends_with(&[0xFF, 0xD9]));
        assert_eq!(capture.stage1_pid(), Some(stage1_pid));

        let try_codec = |capture: &mut LocalCameraCapture, codec: CallVideoCodec| {
            let format = CallVideoFormat {
                codec,
                mode: if codec == CallVideoCodec::Jpeg {
                    CallVideoMode::Transcoded
                } else {
                    CallVideoMode::Passthrough
                },
                max_width: 320,
                max_height: 240,
                max_fps: 15,
                bitrate_kbps: Some(300),
            };
            capture.attach_encoder(format).unwrap();
            assert_eq!(capture.stage1_pid(), Some(stage1_pid));
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut got_wire = None;
            let mut got_self_view = None;
            while Instant::now() < deadline && (got_wire.is_none() || got_self_view.is_none()) {
                if got_wire.is_none() {
                    got_wire = capture.try_recv_encoded();
                }
                if got_self_view.is_none() {
                    got_self_view = capture.try_recv_self_view();
                }
                thread::sleep(Duration::from_millis(20));
            }
            let frame = got_wire.expect("attached encoder should produce a wire frame");
            assert_eq!(frame.codec, codec);
            assert_ne!(frame.flags & FLAG_KEYFRAME, 0);
            if matches!(codec, CallVideoCodec::H265 | CallVideoCodec::H264) {
                assert_ne!(frame.flags & FLAG_CODEC_CONFIG, 0);
                assert_ne!(frame.flags & FLAG_ROTATE_90, 0);
            } else {
                assert!(frame.bytes.starts_with(&[0xFF, 0xD8]));
            }
            assert!(
                got_self_view.is_some(),
                "Stage 1 self-view should keep streaming while {codec:?} encoder is attached"
            );
            assert_eq!(
                capture.stage1_pid(),
                Some(stage1_pid),
                "Stage 1 camera subprocess must not reopen when switching to {codec:?}"
            );
        };

        if has_software_encoder(&caps, CallVideoCodec::H265) || caps.hevc_videotoolbox {
            try_codec(&mut capture, CallVideoCodec::H265);
        }
        if has_software_encoder(&caps, CallVideoCodec::H264) || caps.h264_videotoolbox {
            try_codec(&mut capture, CallVideoCodec::H264);
        }
        try_codec(&mut capture, CallVideoCodec::Jpeg);

        capture.detach_encoder();
        assert!(capture.active_encoder_format().is_none());
        assert!(capture.try_recv_encoded().is_none());
        assert_eq!(capture.stage1_pid(), Some(stage1_pid));
        assert!(capture.is_camera_alive());
    }

    #[cfg(unix)]
    #[test]
    fn split_encoder_videotoolbox_failure_falls_back_without_reopening_camera() {
        let fake = TempFakeFfmpeg::new(
            "split-vt-fallback",
            r#"#!/bin/sh
if [ "$1" = "-hide_banner" ] && [ "$2" = "-encoders" ]; then
  printf ' V..... hevc_videotoolbox\n V..... libx265\n V..... mjpeg\n'
  exit 0
fi
case "$*" in
  *"-f mjpeg pipe:1"*)
    while true; do
      printf '\377\330\377\340\000\020JFIF\000\001\001\000\000\001\000\001\000\000\377\331'
      sleep 0.05
    done
    ;;
  *"yuv4mpegpipe"*)
    echo "Error while opening encoder for output stream #0:0 - maybe incorrect parameters" >&2
    exit 1
    ;;
  *"libx265"*)
    printf 'LIST\000\000\000\000movi00dc\030\000\000\000\000\000\000\001\100\001\000\000\000\001\102\001\000\000\000\001\104\001\000\000\000\001\046\001'
    exec sleep 2
    ;;
esac
exit 1
"#,
        );
        let mut capture = LocalCameraCapture::start_inner(
            &CameraSource::Test,
            320,
            240,
            15,
            Some(&fake.bin),
            true,
        )
        .unwrap();
        let stage1_pid = capture.stage1_pid().unwrap();

        let format = CallVideoFormat {
            codec: CallVideoCodec::H265,
            mode: CallVideoMode::Passthrough,
            max_width: 320,
            max_height: 240,
            max_fps: 15,
            bitrate_kbps: Some(350),
        };
        capture.attach_encoder(format).unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut received = None;
        while Instant::now() < deadline && received.is_none() {
            received = capture.try_recv_encoded();
            thread::sleep(Duration::from_millis(10));
        }
        let frame = received.expect("Stage 2 should transparently fall back to libx265");
        assert_eq!(frame.codec, CallVideoCodec::H265);
        assert_ne!(frame.flags & FLAG_KEYFRAME, 0);
        assert_ne!(frame.flags & FLAG_CODEC_CONFIG, 0);
        assert_eq!(
            capture.stage1_pid(),
            Some(stage1_pid),
            "Stage 2 VideoToolbox fallback must not reopen Stage 1 camera"
        );
        assert!(is_videotoolbox_failed(&fake.bin, CallVideoCodec::H265));
        assert!(capture.try_recv_self_view().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn split_encoder_stage2_crash_recovers_via_request_keyframe_without_reopening_camera() {
        let fake = TempFakeFfmpeg::new(
            "split-stage2-recover",
            r#"#!/bin/sh
MARKER="$(dirname "$0")/marker"
if [ "$1" = "-hide_banner" ] && [ "$2" = "-encoders" ]; then
  printf ' V..... libx264\n V..... mjpeg\n'
  exit 0
fi
case "$*" in
  *"-f mjpeg pipe:1"*)
    while true; do
      printf '\377\330\377\340\000\020JFIF\000\001\001\000\000\001\000\001\000\000\377\331'
      sleep 0.05
    done
    ;;
  *"libx264"*)
    if [ ! -f "$MARKER" ]; then
      touch "$MARKER"
      exit 1
    fi
    printf 'LIST\000\000\000\000movi00dc\014\000\000\000\000\000\000\001\147\102\000\000\000\001\145\210'
    exec sleep 2
    ;;
esac
exit 1
"#,
        );
        let mut capture = LocalCameraCapture::start_inner(
            &CameraSource::Test,
            320,
            240,
            15,
            Some(&fake.bin),
            false,
        )
        .unwrap();
        let stage1_pid = capture.stage1_pid().unwrap();
        let format = CallVideoFormat {
            codec: CallVideoCodec::H264,
            mode: CallVideoMode::Passthrough,
            max_width: 320,
            max_height: 240,
            max_fps: 15,
            bitrate_kbps: Some(300),
        };
        capture.attach_encoder(format).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !capture.has_exited() {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(capture.has_exited());
        assert!(capture.is_camera_alive());

        capture.request_keyframe().unwrap();
        assert_eq!(capture.stage1_pid(), Some(stage1_pid));

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut recovered = None;
        while Instant::now() < deadline && recovered.is_none() {
            recovered = capture.try_recv_encoded();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            recovered.is_some(),
            "Stage 2 should emit frames after request_keyframe recovery"
        );
        assert_eq!(capture.stage1_pid(), Some(stage1_pid));
    }

    #[cfg(unix)]
    #[test]
    fn split_stage1_recovery_preserves_desired_encoder_across_failed_attempt() {
        let fake = TempFakeFfmpeg::new(
            "split-stage1-recover-retry",
            r#"#!/bin/sh
DIR="$(dirname "$0")"
if [ "$1" = "-hide_banner" ] && [ "$2" = "-encoders" ]; then
  printf ' V..... libx264\n V..... mjpeg\n'
  exit 0
fi
case "$*" in
  *"-f mjpeg pipe:1"*)
    if [ ! -f "$DIR/stage1-exited" ]; then
      touch "$DIR/stage1-exited"
      printf '\377\330\377\340\000\020JFIF\000\001\001\000\000\001\000\001\000\000\377\331'
      exit 1
    fi
    while true; do
      printf '\377\330\377\340\000\020JFIF\000\001\001\000\000\001\000\001\000\000\377\331'
      sleep 0.05
    done
    ;;
  *"libx264"*)
    printf 'LIST\000\000\000\000movi00dc\014\000\000\000\000\000\000\001\147\102\000\000\000\001\145\210'
    exec sleep 2
    ;;
esac
exit 1
"#,
        );
        let input_file = fake.dir.join("camera.mp4");
        std::fs::write(&input_file, b"fake").unwrap();

        let mut capture = LocalCameraCapture::start_inner(
            &CameraSource::File(input_file.clone()),
            320,
            240,
            15,
            Some(&fake.bin),
            false,
        )
        .unwrap();
        let format = CallVideoFormat {
            codec: CallVideoCodec::H264,
            mode: CallVideoMode::Passthrough,
            max_width: 320,
            max_height: 240,
            max_fps: 15,
            bitrate_kbps: Some(300),
        };
        capture.attach_encoder(format).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && capture.is_camera_alive() {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(capture.has_exited());

        // Make the first recovery attempt fail before Stage 1 can respawn.
        std::fs::remove_file(&input_file).unwrap();
        assert!(capture.request_keyframe().is_err());
        assert!(
            capture.has_exited(),
            "failed Stage 1 recovery must keep capture flagged as exited"
        );
        assert_eq!(
            capture.desired_encoder_format,
            Some(format),
            "desired Stage 2 format must survive a failed Stage 1 recovery"
        );

        // Restore the source; the next request_keyframe must restart both Stage 1 and Stage 2.
        std::fs::write(&input_file, b"fake").unwrap();
        capture.request_keyframe().unwrap();
        assert_eq!(capture.active_encoder_format(), Some(format));

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut recovered = None;
        while Instant::now() < deadline && recovered.is_none() {
            recovered = capture.try_recv_encoded();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            recovered.is_some(),
            "Stage 2 must re-attach and emit wire frames once Stage 1 recovers"
        );
    }

    #[cfg(unix)]
    #[test]
    fn split_encoder_videotoolbox_only_build_latches_failed_without_reopening_camera() {
        let fake = TempFakeFfmpeg::new(
            "split-vt-only",
            r#"#!/bin/sh
if [ "$1" = "-hide_banner" ] && [ "$2" = "-encoders" ]; then
  printf ' V..... hevc_videotoolbox\n V..... mjpeg\n'
  exit 0
fi
case "$*" in
  *"-f mjpeg pipe:1"*)
    while true; do
      printf '\377\330\377\340\000\020JFIF\000\001\001\000\000\001\000\001\000\000\377\331'
      sleep 0.05
    done
    ;;
  *"yuv4mpegpipe"*)
    echo "Error while opening encoder for output stream #0:0" >&2
    exit 1
    ;;
esac
exit 1
"#,
        );
        let mut capture = LocalCameraCapture::start_inner(
            &CameraSource::Test,
            320,
            240,
            15,
            Some(&fake.bin),
            true,
        )
        .unwrap();
        let stage1_pid = capture.stage1_pid().unwrap();
        let format = CallVideoFormat {
            codec: CallVideoCodec::H265,
            mode: CallVideoMode::Passthrough,
            max_width: 320,
            max_height: 240,
            max_fps: 15,
            bitrate_kbps: Some(350),
        };
        capture.attach_encoder(format).unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !is_videotoolbox_failed(&fake.bin, CallVideoCodec::H265)
        {
            let _ = capture.try_recv_encoded();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(is_videotoolbox_failed(&fake.bin, CallVideoCodec::H265));
        assert!(capture.request_keyframe().is_err());
        assert_eq!(capture.stage1_pid(), Some(stage1_pid));
        assert!(capture.is_camera_alive());
    }

    #[cfg(unix)]
    #[test]
    fn split_encoder_non_encoder_stderr_keeps_videotoolbox_enabled() {
        let fake = TempFakeFfmpeg::new(
            "split-vt-non-enc",
            r#"#!/bin/sh
if [ "$1" = "-hide_banner" ] && [ "$2" = "-encoders" ]; then
  printf ' V..... h264_videotoolbox\n V..... libx264\n V..... mjpeg\n'
  exit 0
fi
case "$*" in
  *"-f mjpeg pipe:1"*)
    while true; do
      printf '\377\330\377\340\000\020JFIF\000\001\001\000\000\001\000\001\000\000\377\331'
      sleep 0.05
    done
    ;;
  *"yuv4mpegpipe"*)
    echo "pipe:0: Invalid data found when processing input" >&2
    exit 1
    ;;
  *"libx264"*)
    printf 'LIST\000\000\000\000movi00dc\014\000\000\000\000\000\000\001\147\102\000\000\000\001\145\210'
    exec sleep 2
    ;;
esac
exit 1
"#,
        );
        let mut capture = LocalCameraCapture::start_inner(
            &CameraSource::Test,
            320,
            240,
            15,
            Some(&fake.bin),
            true,
        )
        .unwrap();
        let stage1_pid = capture.stage1_pid().unwrap();
        let format = CallVideoFormat {
            codec: CallVideoCodec::H264,
            mode: CallVideoMode::Passthrough,
            max_width: 320,
            max_height: 240,
            max_fps: 15,
            bitrate_kbps: Some(350),
        };
        capture.attach_encoder(format).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline
            && capture
                .encoder
                .as_ref()
                .is_some_and(|e| e.using_videotoolbox)
        {
            assert!(
                capture.try_recv_encoded().is_none(),
                "non-encoder input failure must not trigger software fallback"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(capture
            .encoder
            .as_ref()
            .is_some_and(|e| !e.using_videotoolbox && e.allow_videotoolbox));
        assert!(!is_videotoolbox_failed(&fake.bin, CallVideoCodec::H264));
        assert_eq!(capture.stage1_pid(), Some(stage1_pid));
    }
}
