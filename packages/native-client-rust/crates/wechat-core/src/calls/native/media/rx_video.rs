//! Receive-side video track framing, SPS picture-size parsing, recovery gating,
//! and receive-bounds enforcement (zero-copy passthrough when in bounds,
//! dynamic same-codec downscaling or fail-closed drop when oversized).
use super::*;
use crate::call_types::{CallVideoCodec, CallVideoFormat, VIDEO_RECEIVE_TRACK_BASE};
use crate::calls::pcm_envelope::{video_rotation_flags, FLAG_CODEC_CONFIG, FLAG_KEYFRAME};
use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::SyncSender;
use wechat_calls::video_codec::{TranscodeConfig, VideoCodec, VideoTranscoder};
use wechat_protocol::calls::video_packet::{
    ReassembledVideoFrame, VideoRotation, P2S_MAX_SIZE_FORMAT_1080, P2S_MAX_SIZE_FORMAT_480,
    P2S_MAX_SIZE_FORMAT_640, P2S_MAX_SIZE_FORMAT_720,
};
use wechat_protocol::calls::video_qos::POST_DROP_KEYFRAME_HOLD_MS;

#[cfg(test)]
#[path = "rx_video_tests.rs"]
mod tests;

pub(super) const MAX_STALLED_RX_TRANSCODE_FRAMES: u32 = 30;
/// Minimum uptime a newly spawned RX FFmpeg transcoder must reach before the
/// stalled-output heuristic may reset it (prevents killing a fresh decoder during
/// synchronous replay of cached startup frames before stdout has produced output).
pub(super) const MIN_RX_TRANSCODE_STALL_ELAPSED: Duration = Duration::from_secs(2);
/// Maximum time to hold P-frames after a mid-stream drop while waiting for a recovery IDR.
/// If a peer's encoder does not emit an IDR within this window, resume feeding P-frames
/// while continuing periodic background keyframe requests so video does not stay frozen.
pub(super) const POST_DROP_IDR_HOLD: Duration = Duration::from_millis(POST_DROP_KEYFRAME_HOLD_MS);
/// Cadence for background keyframe requests after resuming P-frames without a recovery IDR.
pub(super) const RESUMED_BACKGROUND_IREQ_INTERVAL: Duration = Duration::from_millis(2000);
/// Shortest time between two decoder restarts for a new picture size.
pub(super) const MIN_RX_SIZE_RESTART_INTERVAL: Duration = Duration::from_secs(1);

/// Map the negotiated receive track dimensions to the highest matching P2S size format so
/// SD-only clients do not ask peers for 1080p streams they cannot accept without downscaling.
pub(super) fn p2s_size_format_for_receive(format: Option<CallVideoFormat>) -> u32 {
    let Some(format) = format else {
        return P2S_MAX_SIZE_FORMAT_640;
    };
    let long_edge = format.max_width.max(format.max_height);
    if long_edge >= 1920 {
        P2S_MAX_SIZE_FORMAT_1080
    } else if long_edge >= 1280 {
        P2S_MAX_SIZE_FORMAT_720
    } else if long_edge >= 640 {
        P2S_MAX_SIZE_FORMAT_640
    } else {
        P2S_MAX_SIZE_FORMAT_480
    }
}

pub(super) struct RxFrameSender {
    pub(super) tx: Option<SyncSender<ReassembledVideoFrame>>,
    pub(super) pending_drops: BTreeSet<u32>,
}

impl RxFrameSender {
    pub(super) fn send_or_mark_drop(
        &mut self,
        track_id: u32,
        mut frame: ReassembledVideoFrame,
    ) -> bool {
        let Some(tx) = self.tx.as_ref() else {
            return false;
        };
        if self.pending_drops.contains(&track_id) {
            frame.prior_frames_dropped = true;
        }
        match tx.try_send(frame) {
            Ok(()) => {
                self.pending_drops.remove(&track_id);
                false
            }
            Err(mpsc::TrySendError::Full(_)) => {
                self.pending_drops.insert(track_id);
                true
            }
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        }
    }
}

pub(super) struct RxTrackBridge {
    pub(super) generation: u32,
    pub(super) sequence: u64,
    pub(super) started_keyframe: bool,
    pub(super) pending_gap_after_replay: bool,
    pub(super) drop_hold_since: Option<Instant>,
    pub(super) awaiting_idr_after_resume: bool,
    pub(super) last_background_ireq: Option<Instant>,
    pub(super) source_codec: Option<VideoCodec>,
    pub(super) cached_codec_config: Option<Vec<u8>>,
    /// Cropped picture size from the stream's latest sequence parameter set.
    pub(super) source_size: Option<(u32, u32)>,
    /// True when a matching-codec receive track is downscaling through FFmpeg.
    pub(super) passthrough_downscale: bool,
    /// Avoid repeated FFmpeg spawn attempts after same-codec downscaling fails for a size.
    pub(super) downscale_failed_for: Option<(VideoCodec, Option<(u32, u32)>)>,
    pub(super) decoder_initialized: bool,
    pub(super) rotation: VideoRotation,
    pub(super) transcoder: Option<VideoTranscoder>,
    pub(super) transcoder_started_at: Option<Instant>,
    /// Picture size the running transcoder started with.
    pub(super) transcoder_size: Option<(u32, u32)>,
    /// When the transcoder was last started again for a picture size.
    pub(super) last_size_restart: Option<Instant>,
    pub(super) pending_meta: VecDeque<(u64, VideoRotation)>,
    pub(super) frames_pushed_since_output: u32,
    pub(super) last_timestamp_us: u64,
}

impl RxTrackBridge {
    pub(super) fn new(generation: u32) -> Self {
        Self {
            generation,
            sequence: 0,
            started_keyframe: false,
            pending_gap_after_replay: false,
            drop_hold_since: None,
            awaiting_idr_after_resume: false,
            last_background_ireq: None,
            source_codec: None,
            cached_codec_config: None,
            source_size: None,
            passthrough_downscale: false,
            downscale_failed_for: None,
            decoder_initialized: false,
            rotation: VideoRotation::Deg0,
            transcoder: None,
            transcoder_started_at: None,
            transcoder_size: None,
            last_size_restart: None,
            pending_meta: VecDeque::with_capacity(16),
            frames_pushed_since_output: 0,
            last_timestamp_us: 0,
        }
    }

    pub(super) fn reset_transcoder(&mut self) {
        self.transcoder = None;
        self.transcoder_started_at = None;
        self.transcoder_size = None;
        self.pending_meta.clear();
        self.started_keyframe = false;
        self.decoder_initialized = false;
        self.pending_gap_after_replay = false;
        self.drop_hold_since = None;
        self.awaiting_idr_after_resume = false;
        self.last_background_ireq = None;
        self.frames_pushed_since_output = 0;
    }

    /// Record that the transcoder starts with the access unit `first`.
    pub(super) fn note_transcoder_start(&mut self, codec: VideoCodec, first: &[u8], now: Instant) {
        self.transcoder_started_at = Some(now);
        self.transcoder_size = sequence_picture_size(codec, first);
    }

    /// Start the transcoder again when the keyframe `frame` has a picture it would show at the
    /// wrong size. The keyframe carries its parameter sets, so the new one starts with it.
    ///
    /// Returns `false` when the last such restart is too recent, so the caller can ask for
    /// another keyframe.
    pub(super) fn restart_for_picture_size(
        &mut self,
        codec: VideoCodec,
        frame: &ReassembledVideoFrame,
        now: Instant,
    ) -> bool {
        if !frame.is_keyframe
            || (!frame.has_codec_config && !contains_sps_nalu(codec, &frame.payload))
        {
            return true;
        }
        let Some(shown) = self.transcoder_size else {
            self.transcoder_size = sequence_picture_size(codec, &frame.payload);
            return true;
        };
        if !sequence_picture_sizes(codec, &frame.payload)
            .is_some_and(|sizes| sizes.into_iter().any(|new| needs_new_decoder(shown, new)))
        {
            return true;
        }
        if self
            .last_size_restart
            .is_some_and(|last| now.saturating_duration_since(last) < MIN_RX_SIZE_RESTART_INTERVAL)
        {
            return false;
        }
        self.reset_transcoder();
        self.last_size_restart = Some(now);
        true
    }
}

pub(super) fn should_reset_stalled_transcoder(
    frames_pushed: u32,
    started_at: Option<Instant>,
    now: Instant,
) -> bool {
    frames_pushed >= MAX_STALLED_RX_TRANSCODE_FRAMES
        && started_at.is_some_and(|started| {
            now.saturating_duration_since(started) >= MIN_RX_TRANSCODE_STALL_ELAPSED
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RxRecoveryDecision {
    Pass,
    Drop,
    ResumeAfterHold,
    PassWithBackgroundIReq,
}

/// Gate inter-frame P-frames before the first keyframe or after packet loss.
///
/// Before initial codec configuration arrives (`cached_codec_config.is_none()`), all
/// P-frames are strictly dropped. Once a stream is initialized, a mid-stream drop holds
/// P-frames for at most [`POST_DROP_IDR_HOLD`] waiting for a clean IDR; if the peer does
/// not emit one in time, P-frames resume with periodic background keyframe requests until
/// an IDR arrives.
pub(super) fn evaluate_rx_frame_recovery(
    state: &mut RxTrackBridge,
    is_keyframe: bool,
    prior_frames_dropped: bool,
    now: Instant,
) -> RxRecoveryDecision {
    if is_keyframe {
        state.drop_hold_since = None;
        state.awaiting_idr_after_resume = false;
        state.last_background_ireq = None;
        return RxRecoveryDecision::Pass;
    }
    if prior_frames_dropped {
        if !state.decoder_initialized || state.cached_codec_config.is_none() {
            state.started_keyframe = false;
            state.drop_hold_since = None;
            return RxRecoveryDecision::Drop;
        }
        if state.started_keyframe && !state.awaiting_idr_after_resume {
            state.started_keyframe = false;
            state.drop_hold_since = Some(now);
            return RxRecoveryDecision::Drop;
        }
        if !state.started_keyframe {
            state.drop_hold_since.get_or_insert(now);
        }
    }
    if !state.started_keyframe {
        if state.decoder_initialized && state.cached_codec_config.is_some() {
            if let Some(since) = state.drop_hold_since {
                if now.saturating_duration_since(since) >= POST_DROP_IDR_HOLD {
                    state.started_keyframe = true;
                    state.drop_hold_since = None;
                    state.awaiting_idr_after_resume = true;
                    state.last_background_ireq = Some(now);
                    return RxRecoveryDecision::ResumeAfterHold;
                }
            }
        }
        return RxRecoveryDecision::Drop;
    }
    if state.awaiting_idr_after_resume
        && state
            .last_background_ireq
            .is_none_or(|t| now.saturating_duration_since(t) >= RESUMED_BACKGROUND_IREQ_INTERVAL)
    {
        state.last_background_ireq = Some(now);
        return RxRecoveryDecision::PassWithBackgroundIReq;
    }
    RxRecoveryDecision::Pass
}

pub(super) enum RxFramePrep {
    DropRequestKeyframe {
        missing_initial_config: bool,
    },
    Deliver {
        prepended: Option<Vec<u8>>,
        has_codec_config: bool,
        request_background_keyframe: bool,
        resumed_after_hold: bool,
    },
}

pub(super) fn prepare_rx_video_frame_at(
    state: &mut RxTrackBridge,
    src_codec: VideoCodec,
    is_passthrough: bool,
    frame: &ReassembledVideoFrame,
    now: Instant,
) -> RxFramePrep {
    let has_inline_config = frame.has_codec_config || contains_sps_nalu(src_codec, &frame.payload);
    if has_inline_config {
        if let Some(params) = extract_codec_config_nalus(src_codec, &frame.payload) {
            state.cached_codec_config = Some(params);
        }
    }
    let recovery =
        evaluate_rx_frame_recovery(state, frame.is_keyframe, frame.prior_frames_dropped, now);
    let (request_background_keyframe, resumed_after_hold) = match recovery {
        RxRecoveryDecision::Drop => {
            return RxFramePrep::DropRequestKeyframe {
                missing_initial_config: false,
            };
        }
        RxRecoveryDecision::ResumeAfterHold => (true, true),
        RxRecoveryDecision::PassWithBackgroundIReq => (true, false),
        RxRecoveryDecision::Pass => (false, false),
    };
    let mut prepended: Option<Vec<u8>> = None;
    let mut has_codec_config = has_inline_config;
    if !state.started_keyframe || (is_passthrough && frame.is_keyframe) {
        if !has_inline_config {
            if let Some(params) = state.cached_codec_config.as_deref() {
                let mut combined = Vec::with_capacity(params.len() + frame.payload.len());
                combined.extend_from_slice(params);
                combined.extend_from_slice(&frame.payload);
                prepended = Some(combined);
                has_codec_config = true;
            } else if !state.started_keyframe {
                return RxFramePrep::DropRequestKeyframe {
                    missing_initial_config: true,
                };
            }
        }
        state.started_keyframe = true;
        state.decoder_initialized = true;
    }
    RxFramePrep::Deliver {
        prepended,
        has_codec_config,
        request_background_keyframe,
        resumed_after_hold,
    }
}

pub(super) fn drain_rx_transcoder_output(
    track_id: u32,
    state: &mut RxTrackBridge,
    target_format: CallVideoFormat,
    first_frame_delivered: Option<&AtomicBool>,
    sink: &BackendSink,
    runtime: &tokio::runtime::Handle,
) {
    let generation = state.generation;
    while let Some(encoded) = state
        .transcoder
        .as_mut()
        .and_then(VideoTranscoder::try_recv)
    {
        state.frames_pushed_since_output = 0;
        // When JPEG transcoding drops older intermediate frames in its latest-frame
        // slot, align metadata to the newest pushed entry rather than lagging behind.
        let (ts_us, rot) = if target_format.codec == CallVideoCodec::Jpeg {
            let latest = state.pending_meta.back().copied();
            state.pending_meta.clear();
            latest.unwrap_or((state.last_timestamp_us, state.rotation))
        } else {
            state
                .pending_meta
                .pop_front()
                .unwrap_or((state.last_timestamp_us, state.rotation))
        };
        let mut flags = video_rotation_flags(rot);
        if encoded.is_keyframe {
            flags |= FLAG_KEYFRAME;
        }
        if encoded.has_codec_config {
            flags |= FLAG_CODEC_CONFIG;
        }
        let seq = state.sequence;
        state.sequence = state.sequence.saturating_add(1);
        if runtime
            .block_on(sink.video_frame(
                track_id,
                generation,
                target_format.codec,
                flags,
                seq,
                ts_us,
                &encoded.bytes,
            ))
            .is_ok()
        {
            if let Some(seen) = first_frame_delivered {
                seen.store(true, Ordering::Release);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn process_rx_video_frame(
    is_conference: bool,
    target_format: CallVideoFormat,
    frame: ReassembledVideoFrame,
    tracks: &mut BTreeMap<u32, RxTrackBridge>,
    early_conference_cache: &mut EarlyConferenceFrameCache,
    self_keyframe_tx: &SyncSender<u32>,
    first_frame_delivered: Option<&AtomicBool>,
    sink: &BackendSink,
    runtime: &tokio::runtime::Handle,
    trace: bool,
) {
    process_rx_video_frame_with(
        is_conference,
        target_format,
        frame,
        tracks,
        early_conference_cache,
        self_keyframe_tx,
        first_frame_delivered,
        sink,
        runtime,
        trace,
        &mut VideoTranscoder::start_with_edge_limits,
    );
}

#[allow(clippy::too_many_arguments)]
fn process_rx_video_frame_with(
    is_conference: bool,
    target_format: CallVideoFormat,
    mut frame: ReassembledVideoFrame,
    tracks: &mut BTreeMap<u32, RxTrackBridge>,
    early_conference_cache: &mut EarlyConferenceFrameCache,
    self_keyframe_tx: &SyncSender<u32>,
    first_frame_delivered: Option<&AtomicBool>,
    sink: &BackendSink,
    runtime: &tokio::runtime::Handle,
    trace: bool,
    start_transcoder: &mut impl FnMut(TranscodeConfig) -> Result<VideoTranscoder>,
) {
    let Some(wire_call_codec) = wire_to_call_codec(frame.codec) else {
        // Proprietary codec (e.g. Vcodec1): ignore without breaking the call.
        if trace {
            eprintln!(
                "[wechat-call-video] rx unsupported wire codec={:?} member={} stream={}",
                frame.codec, frame.member_id, frame.stream_id
            );
        }
        return;
    };
    let track_id = if !is_conference {
        VIDEO_RECEIVE_TRACK_BASE
    } else {
        VIDEO_RECEIVE_TRACK_BASE + u32::from(frame.member_id)
    };
    let Some(state) = tracks.get_mut(&track_id) else {
        if is_conference {
            early_conference_cache.push(track_id, frame);
        }
        return;
    };
    if state.pending_gap_after_replay {
        state.pending_gap_after_replay = false;
        if !frame.is_keyframe {
            frame.prior_frames_dropped = true;
        }
    }
    let timestamp_us = u64::from(frame.timestamp_ms) * 1_000;
    let rotation = VideoRotation::from_wire(frame.orientation, is_conference);
    state.last_timestamp_us = timestamp_us;

    let src_codec = to_video_codec(wire_call_codec);
    let dst_codec = to_video_codec(target_format.codec);
    update_source_codec_and_rotation(state, src_codec, dst_codec, &frame, rotation, trace);

    let codec_matches = wire_call_codec == target_format.codec;
    let needs_downscale = update_passthrough_bounds(
        track_id,
        state,
        src_codec,
        codec_matches,
        target_format,
        &frame,
        first_frame_delivered,
        sink,
        runtime,
    );
    if needs_downscale && state.downscale_failed_for == Some((src_codec, state.source_size)) {
        return;
    }

    let is_passthrough = codec_matches && !needs_downscale;
    if !is_passthrough && !state.restart_for_picture_size(src_codec, &frame, Instant::now()) {
        let _ = self_keyframe_tx.try_send(track_id);
    }
    let was_started = state.started_keyframe;
    let Some((prepended, effective_has_codec_config)) = admit_rx_frame(
        track_id,
        state,
        src_codec,
        is_passthrough,
        &frame,
        self_keyframe_tx,
        trace,
    ) else {
        return;
    };

    let push_bytes = prepended.as_deref().unwrap_or(&frame.payload);
    if is_passthrough {
        deliver_passthrough_frame(
            track_id,
            state,
            target_format,
            rotation,
            timestamp_us,
            frame.is_keyframe,
            effective_has_codec_config,
            was_started,
            push_bytes,
            self_keyframe_tx,
            first_frame_delivered,
            sink,
            runtime,
        );
        return;
    }

    push_transcoded_frame(
        track_id,
        state,
        src_codec,
        dst_codec,
        target_format,
        needs_downscale,
        rotation,
        timestamp_us,
        push_bytes,
        self_keyframe_tx,
        trace,
        start_transcoder,
    );
}

fn update_source_codec_and_rotation(
    state: &mut RxTrackBridge,
    src_codec: VideoCodec,
    dst_codec: VideoCodec,
    frame: &ReassembledVideoFrame,
    rotation: VideoRotation,
    trace: bool,
) {
    if state.source_codec != Some(src_codec) {
        if trace {
            eprintln!(
                "[wechat-call-video] rx stream codec={:?} target={:?} orient={} rot={}deg kf={} cfg={}",
                src_codec,
                dst_codec,
                frame.orientation,
                rotation.degrees(),
                frame.is_keyframe,
                frame.has_codec_config
            );
        }
        state.reset_transcoder();
        state.cached_codec_config = None;
        state.source_size = None;
        state.passthrough_downscale = false;
        state.downscale_failed_for = None;
        state.source_codec = Some(src_codec);
    } else if state.rotation != rotation && trace {
        eprintln!(
            "[wechat-call-video] rx rotation change orient={} rot={}deg (no decoder restart)",
            frame.orientation,
            rotation.degrees()
        );
    }
    state.rotation = rotation;
}

#[allow(clippy::too_many_arguments)]
fn update_passthrough_bounds(
    track_id: u32,
    state: &mut RxTrackBridge,
    src_codec: VideoCodec,
    codec_matches: bool,
    target_format: CallVideoFormat,
    frame: &ReassembledVideoFrame,
    first_frame_delivered: Option<&AtomicBool>,
    sink: &BackendSink,
    runtime: &tokio::runtime::Handle,
) -> bool {
    if !codec_matches {
        return false;
    }
    if contains_sps_nalu(src_codec, &frame.payload) {
        let parsed = sequence_edge_envelope(src_codec, &frame.payload);
        if state.source_size != parsed {
            state.source_size = parsed;
            state.downscale_failed_for = None;
        }
    }
    let needs_downscale = !state
        .source_size
        .is_some_and(|size| fits_video_bounds(size, target_format));
    if needs_downscale != state.passthrough_downscale {
        if state.passthrough_downscale {
            drain_rx_transcoder_output(
                track_id,
                state,
                target_format,
                first_frame_delivered,
                sink,
                runtime,
            );
            state.reset_transcoder();
            state.downscale_failed_for = None;
        } else {
            // Unconditionally reset decoder/hold state when entering downscaling so a
            // stale POST_DROP_IDR_HOLD from passthrough cannot resume on a bare P-frame.
            state.reset_transcoder();
        }
        state.passthrough_downscale = needs_downscale;
    }
    needs_downscale
}

fn admit_rx_frame(
    track_id: u32,
    state: &mut RxTrackBridge,
    src_codec: VideoCodec,
    is_passthrough: bool,
    frame: &ReassembledVideoFrame,
    self_keyframe_tx: &SyncSender<u32>,
    trace: bool,
) -> Option<(Option<Vec<u8>>, bool)> {
    match prepare_rx_video_frame_at(state, src_codec, is_passthrough, frame, Instant::now()) {
        RxFramePrep::DropRequestKeyframe {
            missing_initial_config,
        } => {
            if trace {
                if missing_initial_config {
                    eprintln!(
                        "[wechat-call-video] rx dropping initial IDR without codec config track={track_id} codec={:?}; requesting IDR",
                        src_codec
                    );
                } else if frame.prior_frames_dropped {
                    eprintln!(
                        "[wechat-call-video] rx holding P-frames after drop on track={track_id}; requesting IDR"
                    );
                }
            }
            let _ = self_keyframe_tx.try_send(track_id);
            None
        }
        RxFramePrep::Deliver {
            prepended,
            has_codec_config,
            request_background_keyframe,
            resumed_after_hold,
        } => {
            if resumed_after_hold && trace {
                eprintln!(
                    "[wechat-call-video] rx resuming P-frames after {}ms IDR hold on track={track_id} fidx={}; continuing background IDR requests",
                    POST_DROP_IDR_HOLD.as_millis(),
                    frame.frame_index
                );
            }
            if request_background_keyframe {
                let _ = self_keyframe_tx.try_send(track_id);
            }
            Some((prepended, has_codec_config))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn deliver_passthrough_frame(
    track_id: u32,
    state: &mut RxTrackBridge,
    target_format: CallVideoFormat,
    rotation: VideoRotation,
    timestamp_us: u64,
    is_keyframe: bool,
    has_codec_config: bool,
    was_started: bool,
    push_bytes: &[u8],
    self_keyframe_tx: &SyncSender<u32>,
    first_frame_delivered: Option<&AtomicBool>,
    sink: &BackendSink,
    runtime: &tokio::runtime::Handle,
) {
    let mut flags = video_rotation_flags(rotation);
    if is_keyframe {
        flags |= FLAG_KEYFRAME;
    }
    if has_codec_config {
        flags |= FLAG_CODEC_CONFIG;
    }
    let seq = state.sequence;
    state.sequence = state.sequence.saturating_add(1);
    if runtime
        .block_on(sink.video_frame(
            track_id,
            state.generation,
            target_format.codec,
            flags,
            seq,
            timestamp_us,
            push_bytes,
        ))
        .is_ok()
    {
        if let Some(seen) = first_frame_delivered {
            seen.store(true, Ordering::Release);
        }
    } else if !was_started {
        state.started_keyframe = false;
        state.decoder_initialized = false;
        let _ = self_keyframe_tx.try_send(track_id);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_transcoded_frame(
    track_id: u32,
    state: &mut RxTrackBridge,
    src_codec: VideoCodec,
    dst_codec: VideoCodec,
    target_format: CallVideoFormat,
    needs_downscale: bool,
    rotation: VideoRotation,
    timestamp_us: u64,
    push_bytes: &[u8],
    self_keyframe_tx: &SyncSender<u32>,
    trace: bool,
    start_transcoder: &mut impl FnMut(TranscodeConfig) -> Result<VideoTranscoder>,
) {
    // Transcoded receive path: keep the H.265/H.264 decoder running continuously at Deg0
    // across orientation changes and convey display rotation in WXCM flags so rotating a
    // mobile device never kills the decoder or drops P-frames waiting for an IDR keyframe.
    if state.transcoder.is_none() {
        let bitrate_kbps = target_format.bitrate_kbps.unwrap_or_else(|| {
            wechat_call_contracts::video_send_kbps(
                target_format.max_width,
                target_format.max_height,
            )
        });
        match start_transcoder(TranscodeConfig {
            from: src_codec,
            to: dst_codec,
            width: target_format.max_width,
            height: target_format.max_height,
            fps: target_format.max_fps,
            bitrate_kbps,
            rotation: VideoRotation::Deg0,
        }) {
            Ok(transcoder) => {
                state.transcoder = Some(transcoder);
                state.note_transcoder_start(src_codec, push_bytes, Instant::now());
            }
            Err(error) => {
                if trace {
                    eprintln!(
                        "[wechat-call-video] rx transcoder start failed track={track_id}: {error:#}"
                    );
                }
                state.started_keyframe = false;
                state.decoder_initialized = false;
                if needs_downscale {
                    state.downscale_failed_for = Some((src_codec, state.source_size));
                }
                return;
            }
        }
    }
    let Some(transcoder) = state.transcoder.as_mut() else {
        return;
    };
    if let Err(error) = transcoder.push(push_bytes) {
        if trace {
            eprintln!("[wechat-call-video] rx transcoder push failed track={track_id}: {error:#}");
        }
        state.reset_transcoder();
        let _ = self_keyframe_tx.try_send(track_id);
        return;
    }
    state.frames_pushed_since_output = state.frames_pushed_since_output.saturating_add(1);
    if state.pending_meta.len() >= 16 {
        state.pending_meta.pop_front();
    }
    state.pending_meta.push_back((timestamp_us, rotation));
}
