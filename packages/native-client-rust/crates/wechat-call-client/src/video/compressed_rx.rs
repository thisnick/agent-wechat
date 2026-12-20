//! Local FFmpeg compressed-video (`H265AnnexB` / `H264AnnexB`) to full-resolution JPEG
//! decoder pool for desktop passthrough receive tracks.
//!
//! Receiving compressed Annex-B video over the daemon `WXCM` WebSocket avoids the 512 KiB
//! standalone JPEG frame ceiling and daemon-side CPU transcoding, while emitting standard
//! JPEG frames locally so desktop WebViews (including macOS WKWebView) render HD video
//! without WebCodecs H.265 support.

use super::{extract_jpeg_frame_with_limit, find_ffmpeg, spawn_stderr_drain};
use crate::transport::debug_call;
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{self, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use wechat_call_contracts::{
    call_types::CallVideoCodec,
    pcm_envelope::{FLAG_KEYFRAME, MAX_VIDEO_PAYLOAD_BYTES},
};

const MAX_COMPRESSED_INPUT_BYTES: usize = MAX_VIDEO_PAYLOAD_BYTES * 2;
const MAX_DECODED_JPEG_BYTES: usize = 2 * 1024 * 1024;
const INPUT_QUEUE_FRAMES: usize = 16;
const MIN_SIZE_RESTART_INTERVAL: Duration = Duration::from_secs(1);
const KEYFRAME_REQUEST_COOLDOWN: Duration = Duration::from_millis(1200);
const CRASH_RESTART_BACKOFF: Duration = Duration::from_millis(500);
const MAX_CONSECUTIVE_CRASHES: u32 = 4;
const MAX_STALLED_PUSHES: u32 = 30;
const MAX_STALLED_FULL_DROPS: u32 = 4;
const MIN_STALL_ELAPSED: Duration = Duration::from_secs(2);
const HEVC_AUD_NALU: &[u8] = &[0, 0, 0, 1, 0x46, 0x01, 0x50];
const H264_AUD_NALU: &[u8] = &[0, 0, 0, 1, 0x09, 0xf0];

/// Decoded full-resolution JPEG output ready for `ReceiveVideo::drain_raw_frames`.
pub(super) struct DecodedCompressedFrame {
    pub(super) track_id: u32,
    pub(super) generation: u32,
    pub(super) rotation_degrees: u16,
    pub(super) jpeg: Vec<u8>,
}

/// Manages lazy per-track local FFmpeg H.265/H.264 -> JPEG decoders.
pub(super) struct CompressedRxPool {
    ffmpeg_override: Option<PathBuf>,
    tracks: BTreeMap<u32, CompressedRxTrack>,
    pending_keyframe_requests: BTreeSet<u32>,
}

impl CompressedRxPool {
    pub(super) fn new(ffmpeg_override: Option<PathBuf>) -> Self {
        Self {
            ffmpeg_override,
            tracks: BTreeMap::new(),
            pending_keyframe_requests: BTreeSet::new(),
        }
    }

    pub(super) fn remove_track(&mut self, track_id: u32) {
        self.tracks.remove(&track_id);
        self.pending_keyframe_requests.remove(&track_id);
    }

    pub(super) fn take_keyframe_requests(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.pending_keyframe_requests)
            .into_iter()
            .collect()
    }

    /// Push one validated incoming compressed Annex-B frame for `track_id`.
    /// Returns `true` when the frame was accepted into the decoder pipeline.
    pub(super) fn push_frame(
        &mut self,
        track_id: u32,
        generation: u32,
        codec: CallVideoCodec,
        flags: u16,
        rotation_degrees: u16,
        payload: &[u8],
    ) -> bool {
        if payload.is_empty()
            || payload.len() > MAX_COMPRESSED_INPUT_BYTES
            || !matches!(codec, CallVideoCodec::H265 | CallVideoCodec::H264)
        {
            return false;
        }
        let now = Instant::now();
        let entry = self
            .tracks
            .entry(track_id)
            .or_insert_with(|| CompressedRxTrack::new(generation, codec));
        if entry.generation != generation || entry.codec != codec {
            *entry = CompressedRxTrack::new(generation, codec);
        }
        entry.last_rotation_degrees = rotation_degrees;
        let need_kf = entry.push_frame(
            track_id,
            self.ffmpeg_override.as_deref(),
            flags,
            payload,
            now,
        );
        if need_kf {
            self.pending_keyframe_requests.insert(track_id);
        }
        true
    }

    /// Poll all active compressed track decoders for newly decoded JPEG frames and check stalls.
    pub(super) fn poll_ready(&mut self) -> Vec<DecodedCompressedFrame> {
        let now = Instant::now();
        let mut ready = Vec::new();
        for (&track_id, track) in &mut self.tracks {
            if let Some(jpeg) = track.poll_decoded() {
                ready.push(DecodedCompressedFrame {
                    track_id,
                    generation: track.generation,
                    rotation_degrees: track.last_rotation_degrees,
                    jpeg,
                });
            } else if track.check_stalled(track_id, now) {
                self.pending_keyframe_requests.insert(track_id);
            }
        }
        ready
    }
}

struct CompressedRxTrack {
    generation: u32,
    codec: CallVideoCodec,
    last_rotation_degrees: u16,
    cached_config: Option<Vec<u8>>,
    cached_sps: Option<Vec<u8>>,
    started_keyframe: bool,
    last_restart: Option<Instant>,
    last_kf_request: Option<Instant>,
    last_crash_at: Option<Instant>,
    consecutive_crashes: u32,
    spawn_failed: bool,
    frames_pushed_since_output: u32,
    consecutive_full_drops: u32,
    stalled_since: Option<Instant>,
    worker: Option<FfmpegDecodeWorker>,
}

impl Drop for CompressedRxTrack {
    fn drop(&mut self) {
        retire_worker(self.worker.take());
    }
}

impl CompressedRxTrack {
    fn new(generation: u32, codec: CallVideoCodec) -> Self {
        Self {
            generation,
            codec,
            last_rotation_degrees: 0,
            cached_config: None,
            cached_sps: None,
            started_keyframe: false,
            last_restart: None,
            last_kf_request: None,
            last_crash_at: None,
            consecutive_crashes: 0,
            spawn_failed: false,
            frames_pushed_since_output: 0,
            consecutive_full_drops: 0,
            stalled_since: None,
            worker: None,
        }
    }

    fn reset_worker(&mut self) {
        retire_worker(self.worker.take());
        self.started_keyframe = false;
        self.frames_pushed_since_output = 0;
        self.consecutive_full_drops = 0;
        self.stalled_since = None;
    }

    fn should_request_keyframe(&mut self, now: Instant) -> bool {
        if self
            .last_kf_request
            .is_none_or(|prev| now.saturating_duration_since(prev) >= KEYFRAME_REQUEST_COOLDOWN)
        {
            self.last_kf_request = Some(now);
            true
        } else {
            false
        }
    }

    fn is_stalled(&self, now: Instant) -> bool {
        self.worker.is_some()
            && self
                .stalled_since
                .is_some_and(|since| now.saturating_duration_since(since) >= MIN_STALL_ELAPSED)
            && (self.frames_pushed_since_output >= MAX_STALLED_PUSHES
                || self.consecutive_full_drops >= MAX_STALLED_FULL_DROPS)
    }

    fn push_frame(
        &mut self,
        track_id: u32,
        ffmpeg_override: Option<&Path>,
        flags: u16,
        payload: &[u8],
        now: Instant,
    ) -> bool {
        if self.spawn_failed {
            return false;
        }
        let (inline_config, inline_sps) = extract_config_and_sps(self.codec, payload);
        let is_keyframe = is_idr_frame(self.codec, flags, payload);
        if let Some(cfg) = inline_config.as_ref() {
            self.cached_config = Some(cfg.clone());
        }
        if let Some(sps) = inline_sps.as_ref() {
            self.cached_sps = Some(sps.clone());
        }

        // Restart FFmpeg when a keyframe carries a new SPS (for example 320x176 -> 1280x720)
        // so the MJPEG filter chain adopts the new picture dimensions immediately.
        if is_keyframe && inline_sps.is_some() {
            if let Some(worker) = self.worker.as_ref() {
                if worker.initial_sps.as_deref() != inline_sps.as_deref() {
                    if self.last_restart.is_none_or(|prev| {
                        now.saturating_duration_since(prev) >= MIN_SIZE_RESTART_INTERVAL
                    }) {
                        self.reset_worker();
                        self.last_restart = Some(now);
                    } else {
                        // Hold new-resolution P-frames until cooldown expires and a recovery IDR
                        // restarts the worker with the new SPS.
                        self.started_keyframe = false;
                        return self.should_request_keyframe(now);
                    }
                }
            }
        }

        let mut prepended: Option<Vec<u8>> = None;
        if !self.started_keyframe {
            if !is_keyframe {
                return self.should_request_keyframe(now);
            }
            if inline_config.is_none() {
                let Some(cfg) = self.cached_config.as_deref() else {
                    return self.should_request_keyframe(now);
                };
                let mut combined = Vec::with_capacity(cfg.len() + payload.len());
                combined.extend_from_slice(cfg);
                combined.extend_from_slice(payload);
                prepended = Some(combined);
            }
            self.started_keyframe = true;
        }

        if self.worker.is_none() {
            if self
                .last_crash_at
                .is_some_and(|prev| now.saturating_duration_since(prev) < CRASH_RESTART_BACKOFF)
            {
                self.started_keyframe = false;
                return false;
            }
            let Some(ffmpeg) = find_ffmpeg(ffmpeg_override) else {
                self.spawn_failed = true;
                self.started_keyframe = false;
                return false;
            };
            match FfmpegDecodeWorker::spawn(&ffmpeg, self.codec, self.cached_sps.clone()) {
                Ok(worker) => {
                    self.worker = Some(worker);
                    self.frames_pushed_since_output = 0;
                    self.consecutive_full_drops = 0;
                    self.stalled_since = None;
                }
                Err(error) => {
                    debug_call(
                        "video-rx",
                        format_args!(
                            "local compressed decoder start failed track={track_id}: {error:#}"
                        ),
                    );
                    self.spawn_failed = true;
                    self.started_keyframe = false;
                    return false;
                }
            }
        }

        let frame_bytes = prepended.unwrap_or_else(|| payload.to_vec());
        let Some(worker) = self.worker.as_ref() else {
            return false;
        };
        match worker.try_push(frame_bytes) {
            Ok(()) => {
                self.frames_pushed_since_output = self.frames_pushed_since_output.saturating_add(1);
                self.stalled_since.get_or_insert(now);
                false
            }
            Err(TrySendError::Full(_)) => {
                self.consecutive_full_drops = self.consecutive_full_drops.saturating_add(1);
                self.stalled_since.get_or_insert(now);
                self.started_keyframe = false;
                if self.is_stalled(now) {
                    debug_call(
                        "video-rx",
                        format_args!(
                            "local compressed decoder stalled (queue full) track={track_id} pushes={} full_drops={}; resetting",
                            self.frames_pushed_since_output, self.consecutive_full_drops
                        ),
                    );
                    self.reset_worker();
                }
                self.should_request_keyframe(now)
            }
            Err(TrySendError::Disconnected(_)) => {
                let stderr = worker.stderr_summary();
                self.consecutive_crashes = self.consecutive_crashes.saturating_add(1);
                self.last_crash_at = Some(now);
                debug_call(
                    "video-rx",
                    format_args!(
                        "local compressed decoder exited track={track_id} crashes={}/{}: {}",
                        self.consecutive_crashes,
                        MAX_CONSECUTIVE_CRASHES,
                        if stderr.is_empty() {
                            "(no stderr)"
                        } else {
                            &stderr
                        }
                    ),
                );
                self.reset_worker();
                if self.consecutive_crashes >= MAX_CONSECUTIVE_CRASHES {
                    self.spawn_failed = true;
                    return false;
                }
                self.should_request_keyframe(now)
            }
        }
    }

    fn poll_decoded(&mut self) -> Option<Vec<u8>> {
        let worker = self.worker.as_ref()?;
        let jpeg = worker.take_latest()?;
        self.frames_pushed_since_output = 0;
        self.consecutive_full_drops = 0;
        self.stalled_since = None;
        self.consecutive_crashes = 0;
        self.last_crash_at = None;
        Some(jpeg)
    }

    fn check_stalled(&mut self, track_id: u32, now: Instant) -> bool {
        if self.spawn_failed {
            return false;
        }
        if self.is_stalled(now) {
            debug_call(
                "video-rx",
                format_args!(
                    "local compressed decoder stalled track={track_id} pushes={} full_drops={}; resetting",
                    self.frames_pushed_since_output, self.consecutive_full_drops
                ),
            );
            self.reset_worker();
            return self.should_request_keyframe(now);
        }
        false
    }
}

/// Kill and reap an old FFmpeg decode worker off the caller's Tokio/media thread.
fn retire_worker(worker: Option<FfmpegDecodeWorker>) {
    let Some(worker) = worker else {
        return;
    };
    if let Err(err) = thread::Builder::new()
        .name("wx-call-rx-reap".into())
        .spawn(move || drop(worker))
    {
        debug_call(
            "video-rx",
            format_args!("local decoder reaper spawn failed (reaping inline): {err}"),
        );
    }
}

struct LatestDecodedSlot {
    latest: Mutex<Option<Vec<u8>>>,
}

impl LatestDecodedSlot {
    fn new() -> Self {
        Self {
            latest: Mutex::new(None),
        }
    }

    fn publish(&self, jpeg: Vec<u8>) {
        if let Ok(mut guard) = self.latest.lock() {
            *guard = Some(jpeg);
        }
    }

    fn take(&self) -> Option<Vec<u8>> {
        self.latest.lock().ok().and_then(|mut guard| guard.take())
    }
}

struct FfmpegDecodeWorker {
    initial_sps: Option<Vec<u8>>,
    input_tx: Option<SyncSender<Vec<u8>>>,
    latest: Arc<LatestDecodedSlot>,
    child: Option<Child>,
    writer: Option<JoinHandle<()>>,
    reader: Option<JoinHandle<()>>,
    stderr_reader: Option<JoinHandle<()>>,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
}

impl FfmpegDecodeWorker {
    fn spawn(ffmpeg: &Path, codec: CallVideoCodec, initial_sps: Option<Vec<u8>>) -> Result<Self> {
        let (fmt, aud) = match codec {
            CallVideoCodec::H265 => ("hevc", HEVC_AUD_NALU),
            CallVideoCodec::H264 => ("h264", H264_AUD_NALU),
            CallVideoCodec::Jpeg => anyhow::bail!("JPEG does not use compressed RX decoder"),
        };
        let mut cmd = Command::new(ffmpeg);
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-max_alloc",
            "67108864",
            "-protocol_whitelist",
            "pipe",
            "-filter_threads",
            "1",
            "-fflags",
            "+genpts",
            "-flags",
            "low_delay",
            "-probesize",
            "32",
            "-analyzeduration",
            "0",
            "-format_whitelist",
            fmt,
            "-threads",
            "1",
            "-f",
            fmt,
            "-i",
            "pipe:0",
            "-vf",
            "scale=w='min(iw,if(gte(iw,ih),1920,1080))':h='min(ih,if(gte(iw,ih),1080,1920))':force_original_aspect_ratio=decrease:out_range=full,scale=trunc(iw/2)*2:trunc(ih/2)*2:out_range=full",
            "-an",
            "-sn",
            "-dn",
            "-strict",
            "unofficial",
            "-c:v",
            "mjpeg",
            "-threads",
            "1",
            "-pix_fmt",
            "yuv420p",
            "-color_range",
            "pc",
            "-q:v",
            "5",
            "-flush_packets",
            "1",
            "-f",
            "mjpeg",
            "pipe:1",
        ]);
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
            .context("failed to spawn local FFmpeg video decoder")?;
        let mut stdin = child.stdin.take().context("missing FFmpeg decoder stdin")?;
        let stdout = child
            .stdout
            .take()
            .context("missing FFmpeg decoder stdout")?;
        let (stderr_buf, stderr_reader) = spawn_stderr_drain(child.stderr.take(), "wx-call-rx-err");
        let (input_tx, input_rx) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE_FRAMES);
        let latest = Arc::new(LatestDecodedSlot::new());
        let reader_latest = latest.clone();
        let writer = thread::Builder::new()
            .name("wx-call-rx-wr".into())
            .spawn(move || {
                while let Ok(frame) = input_rx.recv() {
                    if stdin.write_all(&frame).is_err()
                        || stdin.write_all(aud).is_err()
                        || stdin.flush().is_err()
                    {
                        break;
                    }
                }
            });
        let writer = match writer {
            Ok(handle) => handle,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(handle) = stderr_reader {
                    let _ = handle.join();
                }
                return Err(error).context("failed to spawn FFmpeg decoder writer thread");
            }
        };
        let reader = thread::Builder::new()
            .name("wx-call-rx-rd".into())
            .spawn(move || read_decoded_mjpeg(stdout, &reader_latest));
        let reader = match reader {
            Ok(handle) => handle,
            Err(error) => {
                drop(input_tx);
                let _ = child.kill();
                let _ = child.wait();
                let _ = writer.join();
                if let Some(handle) = stderr_reader {
                    let _ = handle.join();
                }
                return Err(error).context("failed to spawn FFmpeg decoder reader thread");
            }
        };
        Ok(Self {
            initial_sps,
            input_tx: Some(input_tx),
            latest,
            child: Some(child),
            writer: Some(writer),
            reader: Some(reader),
            stderr_reader,
            stderr_buf,
        })
    }

    fn try_push(&self, frame: Vec<u8>) -> std::result::Result<(), TrySendError<Vec<u8>>> {
        let Some(tx) = self.input_tx.as_ref() else {
            return Err(TrySendError::Disconnected(frame));
        };
        tx.try_send(frame)
    }

    fn take_latest(&self) -> Option<Vec<u8>> {
        self.latest.take()
    }

    fn stderr_summary(&self) -> String {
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
}

impl Drop for FfmpegDecodeWorker {
    fn drop(&mut self) {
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
        if let Some(handle) = self.stderr_reader.take() {
            let _ = handle.join();
        }
    }
}

fn read_decoded_mjpeg(mut stdout: impl Read, latest: &LatestDecodedSlot) {
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut chunk = [0u8; 8192];
    loop {
        let n = match stdout.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);
        while let Some(jpeg) = extract_jpeg_frame_with_limit(&mut buf, MAX_DECODED_JPEG_BYTES) {
            if jpeg.len() <= MAX_DECODED_JPEG_BYTES {
                latest.publish(jpeg);
            }
        }
        if buf.len() > MAX_DECODED_JPEG_BYTES {
            buf.clear();
        }
    }
}

fn for_each_annexb_nalu<'a>(annexb: &'a [u8], mut f: impl FnMut(&'a [u8])) {
    let mut i = 0usize;
    let mut start: Option<usize> = None;
    while i + 3 <= annexb.len() {
        let sc = if annexb[i] == 0 && annexb[i + 1] == 0 {
            if annexb[i + 2] == 1 {
                3
            } else if i + 4 <= annexb.len() && annexb[i + 2] == 0 && annexb[i + 3] == 1 {
                4
            } else {
                0
            }
        } else {
            0
        };
        if sc > 0 {
            if let Some(s) = start {
                f(&annexb[s..i]);
            }
            start = Some(i + sc);
            i += sc;
            continue;
        }
        i += 1;
    }
    if let Some(s) = start {
        if s < annexb.len() {
            f(&annexb[s..]);
        }
    }
}

fn is_idr_frame(codec: CallVideoCodec, flags: u16, annexb: &[u8]) -> bool {
    if (flags & FLAG_KEYFRAME) != 0 {
        return true;
    }
    let mut found = false;
    for_each_annexb_nalu(annexb, |nalu| {
        let Some(&b0) = nalu.first() else {
            return;
        };
        match codec {
            CallVideoCodec::H264 => {
                if (b0 & 0x1f) == 5 {
                    found = true;
                }
            }
            CallVideoCodec::H265 => {
                let nalu_type = (b0 >> 1) & 0x3f;
                if matches!(nalu_type, 19..=21) {
                    found = true;
                }
            }
            CallVideoCodec::Jpeg => {}
        }
    });
    found
}

fn extract_config_and_sps(
    codec: CallVideoCodec,
    annexb: &[u8],
) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let mut config = Vec::new();
    let mut sps: Option<Vec<u8>> = None;
    for_each_annexb_nalu(annexb, |nalu| {
        let Some(&b0) = nalu.first() else {
            return;
        };
        let (is_cfg, is_sps) = match codec {
            CallVideoCodec::H264 => {
                let nt = b0 & 0x1f;
                (matches!(nt, 7 | 8), nt == 7)
            }
            CallVideoCodec::H265 => {
                let nt = (b0 >> 1) & 0x3f;
                (matches!(nt, 32..=34), nt == 33)
            }
            CallVideoCodec::Jpeg => (false, false),
        };
        if is_cfg {
            config.extend_from_slice(&[0, 0, 0, 1]);
            config.extend_from_slice(nalu);
        }
        if is_sps {
            sps = Some(nalu.to_vec());
        }
    });
    ((!config.is_empty()).then_some(config), sps)
}

#[cfg(test)]
#[path = "compressed_rx_tests.rs"]
mod tests;
