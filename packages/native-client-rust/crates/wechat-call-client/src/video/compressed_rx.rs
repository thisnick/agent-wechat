//! Local FFmpeg compressed-video (`H265AnnexB` / `H264AnnexB`) to full-resolution JPEG
//! decoder pool for desktop passthrough receive tracks.
//!
//! Receiving compressed Annex-B video over the daemon `WXCM` WebSocket avoids the 512 KiB
//! standalone JPEG frame ceiling and daemon-side CPU transcoding, while emitting standard
//! JPEG frames locally so desktop WebViews (including macOS WKWebView) render HD video
//! without WebCodecs H.265 support.

#[path = "compressed_rx_worker.rs"]
mod worker;

use super::find_ffmpeg;
use crate::transport::debug_call;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::mpsc::TrySendError,
    time::{Duration, Instant},
};
use wechat_call_contracts::{call_types::CallVideoCodec, pcm_envelope::MAX_VIDEO_PAYLOAD_BYTES};
pub(crate) use worker::{extract_config_and_sps, has_vcl_slice, is_idr_frame};
use worker::{retire_worker, FfmpegDecodeWorker};

const MAX_COMPRESSED_INPUT_BYTES: usize = MAX_VIDEO_PAYLOAD_BYTES * 2;
const MIN_SIZE_RESTART_INTERVAL: Duration = Duration::from_secs(1);
const KEYFRAME_REQUEST_COOLDOWN: Duration = Duration::from_millis(1200);
const POST_DROP_IDR_HOLD: Duration = Duration::from_millis(5000);
const RESUMED_BACKGROUND_IREQ_INTERVAL: Duration = Duration::from_millis(2000);
const CRASH_RESTART_BACKOFF: Duration = Duration::from_millis(500);
const MAX_CONSECUTIVE_CRASHES: u32 = 4;
const MAX_STALLED_PUSHES: u32 = 30;
const MAX_STALLED_FULL_DROPS: u32 = 4;
const MIN_STALL_ELAPSED: Duration = Duration::from_secs(2);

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
    /// Returns `true` when the frame was accepted into the decoder pipeline, or `false` when
    /// invalid or after the local decoder has permanently failed.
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
        match entry.push_frame(
            track_id,
            self.ffmpeg_override.as_deref(),
            flags,
            rotation_degrees,
            payload,
            now,
        ) {
            PushOutcome::Accepted { request_keyframe } => {
                if request_keyframe {
                    self.pending_keyframe_requests.insert(track_id);
                }
                true
            }
            PushOutcome::PermanentlyFailed => false,
        }
    }

    /// Poll all active compressed track decoders for newly decoded JPEG frames, replay any
    /// stashed new-SPS IDR once its restart cooldown expires, and check for stalled workers.
    pub(super) fn poll_ready(&mut self) -> Vec<DecodedCompressedFrame> {
        let now = Instant::now();
        let mut ready = Vec::new();
        for (&track_id, track) in &mut self.tracks {
            if track.flush_pending_sps_restart(track_id, self.ffmpeg_override.as_deref(), now) {
                self.pending_keyframe_requests.insert(track_id);
            }
            if let Some((jpeg, rotation_degrees)) = track.poll_decoded() {
                ready.push(DecodedCompressedFrame {
                    track_id,
                    generation: track.generation,
                    rotation_degrees,
                    jpeg,
                });
            } else if track.check_stalled(track_id, now) {
                self.pending_keyframe_requests.insert(track_id);
            }
        }
        ready
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PushOutcome {
    Accepted { request_keyframe: bool },
    PermanentlyFailed,
}

struct PendingSpsIdr {
    sps: Vec<u8>,
    bytes: Vec<u8>,
    rotation_degrees: u16,
}

struct CompressedRxTrack {
    generation: u32,
    codec: CallVideoCodec,
    cached_config: Option<Vec<u8>>,
    cached_sps: Option<Vec<u8>>,
    started_keyframe: bool,
    decoder_initialized: bool,
    drop_hold_since: Option<Instant>,
    awaiting_idr_after_resume: bool,
    last_bg_kf_request: Option<Instant>,
    pending_sps_idr: Option<PendingSpsIdr>,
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
            cached_config: None,
            cached_sps: None,
            started_keyframe: false,
            decoder_initialized: false,
            drop_hold_since: None,
            awaiting_idr_after_resume: false,
            last_bg_kf_request: None,
            pending_sps_idr: None,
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
        self.decoder_initialized = false;
        self.drop_hold_since = None;
        self.awaiting_idr_after_resume = false;
        self.last_bg_kf_request = None;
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

    fn restart_cooldown_elapsed(&self, now: Instant) -> bool {
        self.last_restart
            .is_none_or(|prev| now.saturating_duration_since(prev) >= MIN_SIZE_RESTART_INTERVAL)
    }

    fn in_crash_backoff(&self, now: Instant) -> bool {
        self.last_crash_at
            .is_some_and(|prev| now.saturating_duration_since(prev) < CRASH_RESTART_BACKOFF)
    }

    fn prepend_cached_config(
        &self,
        inline_config: Option<&[u8]>,
        payload: &[u8],
    ) -> Option<Vec<u8>> {
        if inline_config.is_some() {
            return Some(payload.to_vec());
        }
        let cfg = self.cached_config.as_deref()?;
        let mut combined = Vec::with_capacity(cfg.len() + payload.len());
        combined.extend_from_slice(cfg);
        combined.extend_from_slice(payload);
        Some(combined)
    }

    fn spawn_worker(
        &mut self,
        track_id: u32,
        ffmpeg_override: Option<&Path>,
        initial_sps: Option<Vec<u8>>,
        now: Instant,
    ) -> Result<(), PushOutcome> {
        if self.in_crash_backoff(now) {
            self.started_keyframe = false;
            return Err(PushOutcome::Accepted {
                request_keyframe: false,
            });
        }
        let Some(ffmpeg) = find_ffmpeg(ffmpeg_override) else {
            self.spawn_failed = true;
            self.started_keyframe = false;
            self.pending_sps_idr = None;
            return Err(PushOutcome::PermanentlyFailed);
        };
        match FfmpegDecodeWorker::spawn(&ffmpeg, self.codec, initial_sps) {
            Ok(worker) => {
                self.worker = Some(worker);
                self.frames_pushed_since_output = 0;
                self.consecutive_full_drops = 0;
                self.stalled_since = None;
                Ok(())
            }
            Err(error) => {
                self.consecutive_crashes = self.consecutive_crashes.saturating_add(1);
                self.last_crash_at = Some(now);
                self.started_keyframe = false;
                debug_call(
                    "video-rx",
                    format_args!(
                        "local compressed decoder start failed track={track_id} attempts={}/{}: {error:#}",
                        self.consecutive_crashes, MAX_CONSECUTIVE_CRASHES
                    ),
                );
                if self.consecutive_crashes >= MAX_CONSECUTIVE_CRASHES {
                    self.spawn_failed = true;
                    self.pending_sps_idr = None;
                    return Err(PushOutcome::PermanentlyFailed);
                }
                Err(PushOutcome::Accepted {
                    request_keyframe: self.should_request_keyframe(now),
                })
            }
        }
    }

    /// If a new-SPS IDR was stashed during the 1 s restart cooldown and the cooldown has now
    /// elapsed, restart FFmpeg immediately using that stashed IDR. Returns `true` if a follow-up
    /// keyframe should be requested.
    fn flush_pending_sps_restart(
        &mut self,
        track_id: u32,
        ffmpeg_override: Option<&Path>,
        now: Instant,
    ) -> bool {
        if self.spawn_failed
            || self.pending_sps_idr.is_none()
            || !self.restart_cooldown_elapsed(now)
            || self.in_crash_backoff(now)
        {
            return false;
        }
        let Some(pending) = self.pending_sps_idr.take() else {
            return false;
        };
        self.reset_worker();
        self.last_restart = Some(now);
        self.cached_sps = Some(pending.sps.clone());
        match self.spawn_worker(track_id, ffmpeg_override, Some(pending.sps), now) {
            Ok(()) => {
                self.started_keyframe = true;
                self.decoder_initialized = true;
                match self.submit_to_worker(
                    track_id,
                    pending.bytes,
                    pending.rotation_degrees,
                    now,
                    false,
                ) {
                    PushOutcome::Accepted { request_keyframe } => request_keyframe,
                    PushOutcome::PermanentlyFailed => false,
                }
            }
            Err(PushOutcome::Accepted { request_keyframe }) => request_keyframe,
            Err(PushOutcome::PermanentlyFailed) => false,
        }
    }

    fn push_frame(
        &mut self,
        track_id: u32,
        ffmpeg_override: Option<&Path>,
        flags: u16,
        rotation_degrees: u16,
        payload: &[u8],
        now: Instant,
    ) -> PushOutcome {
        if self.spawn_failed {
            return PushOutcome::PermanentlyFailed;
        }

        let (inline_config, inline_sps) = extract_config_and_sps(self.codec, payload);
        let is_keyframe = is_idr_frame(self.codec, flags, payload);

        let mut request_keyframe = if is_keyframe {
            false
        } else {
            let kf = self.flush_pending_sps_restart(track_id, ffmpeg_override, now);
            if self.spawn_failed {
                return PushOutcome::PermanentlyFailed;
            }
            kf
        };

        if let Some(cfg) = inline_config.as_ref() {
            self.cached_config = Some(cfg.clone());
        }
        if let Some(sps) = inline_sps.as_ref() {
            self.cached_sps = Some(sps.clone());
        }

        // Restart FFmpeg when a keyframe carries a new SPS (for example 320x176 -> 1280x720)
        // so the MJPEG filter chain adopts the new picture dimensions immediately.
        if is_keyframe {
            let effective_sps = inline_sps.as_deref().or(self.cached_sps.as_deref());
            let worker_sps_differs = effective_sps.is_some()
                && self
                    .worker
                    .as_ref()
                    .is_some_and(|w| w.initial_sps.as_deref() != effective_sps);
            if worker_sps_differs {
                if self.restart_cooldown_elapsed(now) {
                    self.pending_sps_idr = None;
                    self.reset_worker();
                    self.last_restart = Some(now);
                } else {
                    // Preserve the new-SPS IDR across the cooldown so we can restart with it
                    // once cooldown expires without waiting for another peer IDR.
                    if let (Some(sps), Some(bytes)) = (
                        effective_sps,
                        self.prepend_cached_config(inline_config.as_deref(), payload),
                    ) {
                        self.pending_sps_idr = Some(PendingSpsIdr {
                            sps: sps.to_vec(),
                            bytes,
                            rotation_degrees,
                        });
                    }
                    self.started_keyframe = false;
                    self.drop_hold_since.get_or_insert(now);
                    return PushOutcome::Accepted {
                        request_keyframe: self.should_request_keyframe(now),
                    };
                }
            } else {
                // Any fresh IDR matching the active worker (or starting a fresh one) supersedes
                // an older stashed IDR.
                self.pending_sps_idr = None;
            }
            self.drop_hold_since = None;
            self.awaiting_idr_after_resume = false;
            self.last_bg_kf_request = None;
        }

        let mut frame_bytes: Option<Vec<u8>> = None;
        if !self.started_keyframe {
            if is_keyframe {
                let Some(bytes) = self.prepend_cached_config(inline_config.as_deref(), payload)
                else {
                    return PushOutcome::Accepted {
                        request_keyframe: self.should_request_keyframe(now),
                    };
                };
                frame_bytes = Some(bytes);
                self.started_keyframe = true;
                self.decoder_initialized = true;
                self.drop_hold_since = None;
            } else if self.pending_sps_idr.is_none()
                && self.decoder_initialized
                && self.cached_config.is_some()
                && self.worker.is_some()
                && self
                    .drop_hold_since
                    .is_some_and(|since| now.saturating_duration_since(since) >= POST_DROP_IDR_HOLD)
            {
                // Match daemon `POST_DROP_IDR_HOLD`: resume P-frames after a bounded hold so peers
                // that ignore keyframe requests do not freeze desktop video indefinitely.
                self.started_keyframe = true;
                self.drop_hold_since = None;
                self.awaiting_idr_after_resume = true;
                self.last_bg_kf_request = Some(now);
                request_keyframe = true;
            } else {
                return PushOutcome::Accepted {
                    request_keyframe: request_keyframe || self.should_request_keyframe(now),
                };
            }
        } else if self.awaiting_idr_after_resume
            && self.last_bg_kf_request.is_none_or(|prev| {
                now.saturating_duration_since(prev) >= RESUMED_BACKGROUND_IREQ_INTERVAL
            })
        {
            self.last_bg_kf_request = Some(now);
            request_keyframe = true;
        }

        if self.worker.is_none() {
            if let Err(outcome) =
                self.spawn_worker(track_id, ffmpeg_override, self.cached_sps.clone(), now)
            {
                return outcome;
            }
        }

        let bytes = frame_bytes.unwrap_or_else(|| payload.to_vec());
        self.submit_to_worker(track_id, bytes, rotation_degrees, now, request_keyframe)
    }

    fn submit_to_worker(
        &mut self,
        track_id: u32,
        frame_bytes: Vec<u8>,
        rotation_degrees: u16,
        now: Instant,
        request_keyframe: bool,
    ) -> PushOutcome {
        let Some(worker) = self.worker.as_ref() else {
            return PushOutcome::Accepted { request_keyframe };
        };
        match worker.try_push(frame_bytes, rotation_degrees) {
            Ok(()) => {
                self.frames_pushed_since_output = self.frames_pushed_since_output.saturating_add(1);
                self.stalled_since.get_or_insert(now);
                PushOutcome::Accepted { request_keyframe }
            }
            Err(TrySendError::Full(_)) => {
                self.consecutive_full_drops = self.consecutive_full_drops.saturating_add(1);
                self.stalled_since.get_or_insert(now);
                self.started_keyframe = false;
                self.drop_hold_since.get_or_insert(now);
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
                PushOutcome::Accepted {
                    request_keyframe: request_keyframe || self.should_request_keyframe(now),
                }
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
                    self.pending_sps_idr = None;
                    return PushOutcome::PermanentlyFailed;
                }
                PushOutcome::Accepted {
                    request_keyframe: request_keyframe || self.should_request_keyframe(now),
                }
            }
        }
    }

    fn poll_decoded(&mut self) -> Option<(Vec<u8>, u16)> {
        let worker = self.worker.as_ref()?;
        let decoded = worker.take_latest()?;
        self.frames_pushed_since_output = 0;
        self.consecutive_full_drops = 0;
        self.stalled_since = None;
        self.consecutive_crashes = 0;
        self.last_crash_at = None;
        Some(decoded)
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

#[cfg(test)]
#[path = "compressed_rx_tests.rs"]
mod tests;
