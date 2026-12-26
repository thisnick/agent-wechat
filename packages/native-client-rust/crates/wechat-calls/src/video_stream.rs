//! Shared per-peer video receive recovery and outbound video burst pacing.
//!
//! Composes the deterministic wire/QoS building blocks from
//! [`wechat_protocol::calls::video_packet`] and [`wechat_protocol::calls::video_qos`]
//! so direct and conference media workers execute the same reassembly, NACK,
//! P2S telemetry, keyframe recovery and TX pacing logic with zero raw byte slicing.

use crate::native_media::{DirectVideoTx, TxVideoQueue};
use anyhow::Result;
use std::{collections::VecDeque, sync::mpsc::Receiver};
use wechat_protocol::calls::{
    vcodec1::Vcodec1Converter,
    video_packet::{
        p2s_codec_support_for, parse_rsm_packet_header, ReassembledVideoFrame, RsmIngestOutcome,
        RsmPacketHeader, RsmVideoPacketizer, RsmVideoReassembler, VideoP2sReport, VideoWireCodec,
        P2S_CODEC_SUPPORT_H264_H265, P2S_CODEC_SUPPORT_VCODEC1, P2S_MAX_SIZE_FORMAT_640,
    },
    video_qos::{ScheduledIRequest, VideoKeyframePolicy, VideoNackTracker, VideoP2sAccumulator},
};

const VF_METADATA_INTERVAL_MS: u64 = 500;
/// `decode_type` of a P2S report sent before any video packet. Encoded as decoder type 0
/// (nothing decoded yet), as for any wire codec this client doesn't decode.
const NO_RX_CODEC: u32 = 0xff;

/// Keyframe requests to send, at most one a second, when watching starts again. They stop at
/// the first keyframe.
const WATCH_KEYFRAME_REQUESTS: u8 = 3;

/// `u8VCodecSupport` before any video arrived: the standard codecs among those the peer can
/// encode, or Vcodec1 when it names none, as official receivers offer.
pub(crate) fn startup_codec_support(peer_enc_mask: u32) -> u32 {
    match peer_enc_mask & P2S_CODEC_SUPPORT_H264_H265 {
        0 => P2S_CODEC_SUPPORT_VCODEC1,
        mask => mask,
    }
}

/// Result of feeding one authenticated inbound RSM video packet into [`VideoStreamReceiver`].
pub(crate) struct VideoIngestBatch {
    /// Parsed RSM header, or `None` when the raw packet failed header validation.
    pub(crate) header: Option<RsmPacketHeader>,
    /// In-order reassembled frames completed or unblocked by this packet.
    pub(crate) frames: Vec<ReassembledVideoFrame>,
    /// True when a frame assembly dropped or errored and needs keyframe recovery.
    pub(crate) assembly_dropped: bool,
    /// Parse or reassembly error, if any (captured for diagnostics).
    pub(crate) ingest_error: Option<anyhow::Error>,
}

/// Unified per-sender video receive state shared by direct calls and conference receivers.
pub(crate) struct VideoStreamReceiver {
    reassembler: RsmVideoReassembler,
    nack_tracker: VideoNackTracker,
    telemetry: VideoP2sAccumulator,
    keyframe_policy: VideoKeyframePolicy,
    vcodec1: Vcodec1Converter,
    media_seen: bool,
    /// False while nobody watches: packets are counted, but no frame is passed on and nothing
    /// is asked of the sender.
    watching: bool,
    /// Frames were withheld, so no frame is passed on before the next keyframe.
    withheld: bool,
    /// Normal P2S `u8MaxSizeFormat` reported at startup and steady state.
    normal_max_size_format: u32,
}

impl VideoStreamReceiver {
    /// Create a fresh receiver anchored at `now_ms`.
    pub(crate) fn new(now_ms: u64) -> Self {
        Self {
            reassembler: RsmVideoReassembler::new(),
            nack_tracker: VideoNackTracker::new(),
            telemetry: VideoP2sAccumulator::new(now_ms),
            keyframe_policy: VideoKeyframePolicy::new(now_ms),
            vcodec1: Vcodec1Converter::new(),
            media_seen: false,
            watching: true,
            withheld: false,
            normal_max_size_format: P2S_MAX_SIZE_FORMAT_640,
        }
    }

    /// Enable proactive initial keyframe requests (used on direct calls before initial sync).
    pub(crate) fn with_proactive_initial_requests(mut self, max_attempts: u8) -> Self {
        self.keyframe_policy = self
            .keyframe_policy
            .with_proactive_initial_requests(max_attempts);
        self
    }

    /// Configure normal and keyframe-recovery `u8MaxSizeFormat` values reported in P2S.
    pub(crate) fn with_max_size_formats(mut self, normal: u32, recovery: u32) -> Self {
        self.normal_max_size_format = normal;
        self.keyframe_policy = self.keyframe_policy.with_max_size_formats(normal, recovery);
        self
    }

    /// Atomically reset reassembly, NACK history, P2S telemetry and keyframe-sync state.
    pub(crate) fn reset(&mut self, now_ms: u64) {
        self.reassembler.reset();
        self.nack_tracker.reset();
        self.telemetry.reset(now_ms);
        self.keyframe_policy.reset(now_ms);
        self.vcodec1 = Vcodec1Converter::new();
        self.media_seen = false;
        self.withheld = false;
    }

    /// Start or stop passing frames on. Starting again asks the sender for a full picture.
    pub(crate) fn set_watching(&mut self, watching: bool) {
        if self.watching == watching {
            return;
        }
        self.watching = watching;
        self.nack_tracker.reset();
        self.telemetry.forget_playback();
        if watching {
            self.vcodec1 = Vcodec1Converter::new();
            self.keyframe_policy.resume();
            self.keyframe_policy
                .queue_local_request(WATCH_KEYFRAME_REQUESTS);
        } else {
            self.keyframe_policy.pause();
        }
    }

    /// Whether frames are passed on.
    pub(crate) fn is_watching(&self) -> bool {
        self.watching
    }

    /// Last video stream ID observed on an authenticated inbound RSM video packet or frame.
    pub(crate) fn last_stream_id(&self) -> Option<u8> {
        self.keyframe_policy.last_stream_id()
    }

    /// Latest unwrapped 64-bit `total_pkg_seq` observed on inbound RSM video packets.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn last_total_pkg_seq(&self) -> Option<u64> {
        self.keyframe_policy.last_total_pkg_seq()
    }

    /// Return `true` when inbound video packets or frames arrived in the active telemetry window.
    pub(crate) fn has_active_video_window(&self) -> bool {
        self.telemetry.has_active_window()
    }

    /// Return `true` once an inbound media packet has shown which codec the sender uses.
    pub(crate) fn has_rx_codec(&self) -> bool {
        self.telemetry.rx_codec().is_some()
    }

    /// Return `true` once a media packet of any codec arrived, even one this client can't
    /// decode. Probe and orientation packets don't count.
    pub(crate) fn has_rx_media(&self) -> bool {
        self.media_seen
    }

    /// Return `true` once codec parameter sets and a keyframe have been observed.
    pub(crate) fn is_keyframe_synced(&self) -> bool {
        self.keyframe_policy.is_keyframe_synced()
    }

    /// Recommended P2S heartbeat interval in milliseconds (`550` pre-sync, `1000` steady-state).
    pub(crate) fn recommended_p2s_interval_ms(&self) -> u64 {
        self.keyframe_policy.recommended_p2s_interval_ms()
    }

    /// Ingest one decrypted `0x20..=0x2f` RSM video packet at `now_ms`, updating NACK tracking,
    /// P2S telemetry, frame reassembly and keyframe-sync policy in one pass.
    pub(crate) fn ingest_rsm(
        &mut self,
        channel_stream_id: u8,
        raw: &[u8],
        now_ms: u64,
    ) -> VideoIngestBatch {
        self.ingest_rsm_packet(channel_stream_id, raw, false, now_ms)
    }

    /// Ingest the original RSM packet carried by a `0x67` ARQ response (a retransmission
    /// answering one of our NACKs). It joins its pending frame like any other packet and
    /// counts toward the P2S `u16RecvArqRespPkgs` field.
    pub(crate) fn ingest_rsm_arq_response(
        &mut self,
        channel_stream_id: u8,
        raw: &[u8],
        now_ms: u64,
    ) -> VideoIngestBatch {
        self.ingest_rsm_packet(channel_stream_id, raw, true, now_ms)
    }

    fn ingest_rsm_packet(
        &mut self,
        channel_stream_id: u8,
        raw: &[u8],
        arq_response: bool,
        now_ms: u64,
    ) -> VideoIngestBatch {
        let header = match parse_rsm_packet_header(raw) {
            Ok(h) => h,
            Err(err) => {
                if self.watching {
                    self.keyframe_policy.note_assembly_drop();
                    self.keyframe_policy.track_keyframe_wait(now_ms);
                }
                return VideoIngestBatch {
                    header: None,
                    frames: Vec::new(),
                    assembly_dropped: true,
                    ingest_error: Some(err),
                };
            }
        };

        // Accept a retransmission only for a packet we are still missing: it was requested,
        // and a replayed or duplicate one cannot reopen frames that already finished.
        if arq_response
            && !header
                .pkg_seq
                .is_some_and(|seq| self.nack_tracker.is_missing(seq))
        {
            return VideoIngestBatch {
                header: Some(header),
                frames: Vec::new(),
                assembly_dropped: false,
                ingest_error: None,
            };
        }
        self.keyframe_policy
            .observe_packet(channel_stream_id, &header);
        let gap_filled = self.nack_tracker.observe_header(&header, now_ms);
        let arq_recovered = arq_response || gap_filled;
        self.media_seen |= header.pkg_seq.is_some();
        self.telemetry
            .observe_packet(&header, raw.len(), arq_recovered, now_ms);
        self.nack_tracker.set_jitter_ms(self.telemetry.jitter_ms());

        let mut frames = Vec::new();
        let mut assembly_dropped = false;
        let mut ingest_error = None;
        match self.reassembler.ingest_with_header(raw, &header) {
            Ok(RsmIngestOutcome::Frame(frame)) => {
                frames.push(frame);
            }
            Ok(RsmIngestOutcome::FrameDroppedNeedKeyframe) => {
                assembly_dropped = true;
                self.keyframe_policy.note_assembly_drop();
            }
            Err(err) => {
                assembly_dropped = true;
                ingest_error = Some(err);
                self.keyframe_policy.note_assembly_drop();
            }
            Ok(RsmIngestOutcome::Pending) => {}
        }
        while let Some(next_frame) = self.reassembler.pop_ready() {
            frames.push(next_frame);
        }

        if !self.watching {
            for frame in &frames {
                // Received, but not played.
                self.telemetry.observe_frame(frame, false, now_ms);
            }
            self.withheld |= !frames.is_empty();
            // Nothing is asked for, whatever was lost in this packet or before.
            self.keyframe_policy.pause();
            return VideoIngestBatch {
                header: Some(header),
                frames: Vec::new(),
                assembly_dropped: false,
                ingest_error: None,
            };
        }

        // Official senders switch to Vcodec1 when the server's QoS selects it; rewrap it as
        // standard H.264 so keyframe tracking, decoding and passthrough treat it as H.264.
        let mut normalized = Vec::with_capacity(frames.len());
        for mut frame in frames {
            if frame.codec == VideoWireCodec::Vcodec1 {
                match self.vcodec1.convert_frame(&frame.payload) {
                    Ok(converted) => {
                        frame.codec = VideoWireCodec::H264;
                        frame.payload = converted.annexb;
                        frame.is_keyframe = converted.is_keyframe;
                        frame.has_codec_config = converted.has_codec_config;
                    }
                    Err(err) => {
                        assembly_dropped = true;
                        self.keyframe_policy.note_assembly_drop();
                        ingest_error.get_or_insert(err);
                        continue;
                    }
                }
            }
            normalized.push(frame);
        }
        let mut frames = normalized;
        frames.retain_mut(|frame| {
            self.withheld &= !frame.is_keyframe;
            // While it waits for a keyframe, each frame counts as a drop, which asks again.
            frame.prior_frames_dropped |= self.withheld;
            assembly_dropped |= self.keyframe_policy.observe_frame(frame);
            self.telemetry
                .observe_frame(frame, self.keyframe_policy.is_keyframe_synced(), now_ms);
            !self.withheld
        });

        self.keyframe_policy.track_keyframe_wait(now_ms);
        VideoIngestBatch {
            header: Some(header),
            frames,
            assembly_dropped,
            ingest_error,
        }
    }

    /// Queue a bounded local decoder/client keyframe request retry budget.
    pub(crate) fn queue_local_keyframe_request(&mut self, retries: u8) {
        if !self.watching {
            return;
        }
        self.keyframe_policy.queue_local_request(retries);
    }

    /// Queue a bounded local decoder/client keyframe request targeted to `target_member`.
    pub(crate) fn queue_local_keyframe_request_for(&mut self, target_member: u16, retries: u8) {
        if !self.watching {
            return;
        }
        self.keyframe_policy
            .queue_local_request_for(target_member, retries);
    }

    /// Poll due `0x06` ARQ/NACK missing packet sequence ranges at `now_ms`.
    pub(crate) fn poll_due_nack(&mut self, now_ms: u64) -> Option<(u8, Vec<(u16, u16)>)> {
        if !self.watching {
            return None;
        }
        self.nack_tracker.poll_due_ranges(now_ms)
    }

    /// Poll due `0x66 IRequest` packets at `now_ms`.
    pub(crate) fn poll_due_irequests(
        &mut self,
        local_member: u16,
        target_member: u16,
        now_ms: u64,
    ) -> Vec<ScheduledIRequest> {
        if !self.watching {
            return Vec::new();
        }
        self.keyframe_policy
            .poll_due(local_member, target_member, now_ms)
    }

    /// Record outbound encoded video bytes (used by direct calls where TX/RX share one report).
    pub(crate) fn observe_tx_frame(&mut self, bytes: usize) {
        self.telemetry.observe_tx_frame(bytes);
    }

    /// P2S report to send at `now_ms` while no video has arrived. Some senders start their
    /// video only after the receiver reported, so official receivers send these defaults from
    /// the start: the requested picture and rate, nothing decoded or played yet, no freeze.
    pub(crate) fn startup_p2s(
        &mut self,
        remote_member: u16,
        peer_enc_mask: u32,
        now_ms: u64,
    ) -> VideoP2sReport {
        // Keep the window current, so the first live report covers only its own interval.
        let _ = self.telemetry.snapshot(remote_member, 1, 0, 0, now_ms);
        VideoP2sReport {
            remote_member_id: u32::from(remote_member),
            stream_id: 1,
            // No link entry: nothing arrived over any connection yet.
            conn_id: 0,
            est_bw_kbps: 0,
            send_kbps: 500,
            recv_kbps: 500,
            send_fps: 15,
            recv_fps: 15,
            capt_fps: 15,
            play_fps: 0,
            codec_support_mask: startup_codec_support(peer_enc_mask),
            decode_type: NO_RX_CODEC,
            max_size_format: self.normal_max_size_format,
            ..VideoP2sReport::default()
        }
    }

    /// Snapshot the current P2S telemetry window for `remote_member` at `now_ms`.
    pub(crate) fn snapshot_p2s(
        &mut self,
        remote_member: u16,
        conn_id: u32,
        codec_support_mask: u32,
        now_ms: u64,
    ) -> VideoP2sReport {
        let mut report = self.telemetry.snapshot(
            remote_member,
            self.last_stream_id().unwrap_or(1),
            conn_id,
            codec_support_mask,
            now_ms,
        );
        report.max_size_format = self.keyframe_policy.requested_max_size_format(now_ms);
        report.codec_support_mask = p2s_codec_support_for(report.decode_type, codec_support_mask);
        report
    }
}

/// Outcome returned by the host transmit callback passed to [`VideoTxPacer::drain_and_pace`].
pub(crate) enum VideoTxSendAction {
    Sent,
    /// Retain the exact unsent datagram for the next media loop pass.
    Blocked(Vec<u8>),
    /// Video generation or call authority changed; clear pending packets for the old generation.
    StaleGeneration,
    /// 16-bit video sequence space was exhausted; stop outbound video cleanly without aborting audio.
    SequenceExhausted,
}

impl VideoTxSendAction {
    pub(crate) fn submit(
        retry: Option<Vec<u8>>,
        packet: impl FnOnce() -> Result<Vec<u8>>,
        send: impl FnOnce(&[u8]) -> Result<bool>,
    ) -> Result<Self> {
        let datagram = match retry.map(Ok).unwrap_or_else(packet) {
            Ok(bytes) => bytes,
            Err(_) => return Ok(Self::SequenceExhausted),
        };
        if send(&datagram)? {
            Ok(Self::Sent)
        } else {
            Ok(Self::Blocked(datagram))
        }
    }
}

// Match the video bridge's one-second frame age budget.
const MAX_STALLED_FRAME_MS: u64 = 1_000;

/// Shared outbound video packetizer, orientation metadata scheduler and burst pacer.
pub(crate) struct VideoTxPacer {
    packetizer: RsmVideoPacketizer,
    queue: TxVideoQueue,
    pending_packets: VecDeque<(u32, Vec<u8>)>,
    retry: Option<Vec<u8>>,
    frame_started_ms: u64,
    awaiting_keyframe: bool,
    exhausted: bool,
    last_vf_tx_ms: Option<u64>,
}

impl VideoTxPacer {
    /// Construct a pacer bound to `own_member` and `stream_id` with default `+90° CW` orientation.
    pub(crate) fn new(own_member: u16, stream_id: u8) -> Self {
        Self::with_orientation(own_member, stream_id, 1)
    }

    /// Construct a pacer bound to `own_member` and `stream_id` with wire orientation code
    /// (`1` = `+90° CW` for 90° CCW mobile/conference streams, `2` = `0°` for upright desktop streams).
    pub(crate) fn with_orientation(own_member: u16, stream_id: u8, orientation: u8) -> Self {
        Self {
            packetizer: RsmVideoPacketizer::new(own_member, stream_id)
                .with_orientation(orientation),
            queue: TxVideoQueue::new(),
            pending_packets: VecDeque::new(),
            retry: None,
            frame_started_ms: 0,
            awaiting_keyframe: false,
            exhausted: false,
            last_vf_tx_ms: None,
        }
    }

    /// Return `true` while paced packets of a multi-packet frame are still queued for transmit.
    pub(crate) fn has_pending_packets(&self) -> bool {
        !self.pending_packets.is_empty()
    }

    /// Drain at most one next outbound frame when idle and transmit up to `max_burst` packets.
    /// Returns true when the sender needs a new keyframe after persistent backpressure or queue overflow.
    pub(crate) fn drain_and_pace(
        &mut self,
        rx: &Receiver<DirectVideoTx>,
        current_vgen: u32,
        now_ms: u64,
        max_burst: usize,
        mut on_new_frame: impl FnMut(usize),
        mut send_packet: impl FnMut(u32, &[u8], Option<Vec<u8>>) -> Result<VideoTxSendAction>,
    ) -> Result<bool> {
        if current_vgen == 0 || self.exhausted {
            self.queue.clear();
            self.pending_packets.clear();
            self.retry = None;
            self.awaiting_keyframe = false;
            self.last_vf_tx_ms = None;
            return Ok(false);
        }
        let overflow_refresh = self.queue.drain(rx, current_vgen);
        self.pending_packets
            .retain(|(gen_id, _)| *gen_id == current_vgen);
        if self.pending_packets.is_empty() {
            self.retry = None;
            while let Some(frame) = self.queue.pop_next() {
                if self.awaiting_keyframe
                    && !wechat_protocol::calls::video_packet::is_annexb_keyframe(
                        frame.codec,
                        &frame.annexb,
                    )
                {
                    continue;
                }
                if let Ok(pkts) = self.packetizer.packetize(
                    frame.codec,
                    &frame.annexb,
                    frame.timestamp_ms,
                    frame.fps,
                    frame.kbps,
                ) {
                    self.awaiting_keyframe = false;
                    self.frame_started_ms = now_ms;
                    on_new_frame(frame.annexb.len());
                    for pkt in pkts {
                        self.pending_packets.push_back((current_vgen, pkt));
                    }
                    if self
                        .last_vf_tx_ms
                        .is_none_or(|t| now_ms.saturating_sub(t) >= VF_METADATA_INTERVAL_MS)
                    {
                        if let Ok(vf) = self.packetizer.build_orientation_metadata_packet(
                            frame.codec,
                            frame.timestamp_ms,
                            frame.fps,
                        ) {
                            self.pending_packets.push_back((current_vgen, vf));
                            self.last_vf_tx_ms = Some(now_ms);
                        }
                    }
                }
                break;
            }
        }
        if self.retry.is_some()
            && now_ms.saturating_sub(self.frame_started_ms) >= MAX_STALLED_FRAME_MS
        {
            self.retry = None;
            self.pending_packets.clear();
            // Keep a waiting keyframe while discarding stale dependent frames.
            self.queue.drop_leading_non_keyframes();
            self.last_vf_tx_ms = None;
            self.awaiting_keyframe = true;
            return Ok(true);
        }
        for _ in 0..max_burst {
            let Some((pkt_gen, pkt)) = self.pending_packets.front() else {
                break;
            };
            match send_packet(*pkt_gen, pkt, self.retry.take())? {
                VideoTxSendAction::Sent => {
                    self.pending_packets.pop_front();
                }
                VideoTxSendAction::Blocked(datagram) => {
                    self.retry = Some(datagram);
                    break;
                }
                VideoTxSendAction::StaleGeneration => {
                    self.pending_packets.clear();
                    return Ok(false);
                }
                VideoTxSendAction::SequenceExhausted => {
                    self.pending_packets.clear();
                    self.queue.clear();
                    self.exhausted = true;
                    return Ok(false);
                }
            }
        }
        Ok(overflow_refresh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use wechat_protocol::{
        calls::{
            video_packet::{encode_p2s_report, parse_rsm_packet_header, VideoWireCodec},
            video_qos::KeyframeRequestReason,
        },
        protobuf as p,
    };

    #[test]
    fn video_stream_receiver_unifies_reassembly_nack_p2s_and_irequest_reset() {
        let mut rx = VideoStreamReceiver::new(0).with_proactive_initial_requests(6);
        let mut tx = RsmVideoPacketizer::new(7, 2)
            .with_orientation(1)
            .with_chunk_bytes(80)
            .unwrap();

        // Send a 3-packet P-frame before keyframe sync, dropping packet 1 to test NACK + P2S stall.
        let mut p_frame = vec![0, 0, 0, 1, 0x41, 0x9a];
        p_frame.extend((0..180u16).map(|i| (i & 0xff) as u8));
        let p_pkts = tx
            .packetize(VideoWireCodec::H264, &p_frame, 100, 15, 500)
            .unwrap();
        assert_eq!(p_pkts.len(), 3);

        let b0 = rx.ingest_rsm(2, &p_pkts[0], 50);
        assert!(b0.header.is_some());
        assert!(b0.frames.is_empty());
        // Skip p_pkts[1] and deliver p_pkts[2] -> creates a 1-packet NACK gap.
        let _ = rx.ingest_rsm(2, &p_pkts[2], 60);
        let (arq_seq, ranges) = rx
            .poll_due_nack(105)
            .expect("missing packet 1 should produce a NACK after reorder delay");
        assert_eq!(arq_seq, 1);
        assert_eq!(ranges, vec![(2, 3)]);

        // Retransmitting p_pkts[1] completes the P-frame and counts ARQ recovery.
        let b1 = rx.ingest_rsm(2, &p_pkts[1], 120);
        assert_eq!(b1.frames.len(), 1);
        assert!(!rx.is_keyframe_synced());
        assert_eq!(rx.recommended_p2s_interval_ms(), 550);

        // Pre-sync P2S reports nothing played, and the wait for the first frame is no freeze.
        let rep = rx.snapshot_p2s(7, 1, 0x1d, 600);
        assert_eq!(rep.stream_id, 2);
        assert_eq!(rep.recv_arq_resp_pkgs, 1);
        assert_eq!(rep.play_fps, 0);
        assert_eq!(rep.heavy_freeze_cnt, 0);

        // Proactive initial IRequest fires at >= 500 ms with force = true.
        let ireqs = rx.poll_due_irequests(3, 7, 600);
        assert_eq!(ireqs.len(), 1);
        assert_eq!(ireqs[0].reason, KeyframeRequestReason::InitialSync);
        assert_eq!(ireqs[0].stream_id, 2);
        assert!(ireqs[0].force);

        // Self-contained H.264 IDR completes sync and switches P2S cadence back to 1000 ms.
        let idr = vec![
            0, 0, 0, 1, 0x67, 0x64, 0x00, 0x16, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
            0xaa, 0xbb,
        ];
        let idr_pkts = tx
            .packetize(VideoWireCodec::H264, &idr, 700, 15, 500)
            .unwrap();
        let mut completed = 0usize;
        for pkt in &idr_pkts {
            completed += rx.ingest_rsm(2, pkt, 700).frames.len();
        }
        assert_eq!(completed, 1);
        assert!(rx.is_keyframe_synced());
        assert_eq!(rx.recommended_p2s_interval_ms(), 1000);

        // Reset clears all state atomically.
        rx.reset(1000);
        assert_eq!(rx.last_stream_id(), None);
        assert_eq!(rx.last_total_pkg_seq(), None);
        assert!(!rx.is_keyframe_synced());
        assert!(!rx.has_active_video_window());
    }

    #[test]
    fn unwatched_video_is_counted_but_not_passed_on_until_a_keyframe() {
        let idr = [
            0, 0, 0, 1, 0x67, 0x64, 0x00, 0x16, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
            0xaa, 0xbb,
        ];
        let p_frame = [0, 0, 0, 1, 0x41, 0x9a, 0x11, 0x22];
        let mut rx = VideoStreamReceiver::new(0);
        let mut tx = RsmVideoPacketizer::new(7, 1);
        let mut feed = |rx: &mut VideoStreamReceiver, frame: &[u8], at: u64| {
            tx.packetize(VideoWireCodec::H264, frame, at as u32, 15, 300)
                .unwrap()
                .iter()
                .flat_map(|packet| rx.ingest_rsm(1, packet, at).frames)
                .collect::<Vec<_>>()
        };
        assert_eq!(feed(&mut rx, &idr, 0).len(), 1);
        assert_eq!(feed(&mut rx, &p_frame, 66).len(), 1);
        let _ = rx.snapshot_p2s(7, 1, 0x1c, 100);

        rx.set_watching(false);
        // A keyframe request from a decoder that is winding down isn't sent either.
        rx.queue_local_keyframe_request(3);
        for frame in 0..30u64 {
            assert!(feed(&mut rx, &p_frame, 133 + frame * 66).is_empty());
        }
        assert!(rx.poll_due_irequests(3, 7, 2_100).is_empty());
        assert!(rx.poll_due_nack(2_100).is_none());
        let report = rx.snapshot_p2s(7, 1, 0x1c, 2_100);
        assert!(report.recv_kbps > 0 && report.recv_fps > 0 && report.est_bw_kbps == 0);
        assert_eq!((report.play_fps, report.play_frames), (0, 0));
        assert_eq!((report.heavy_freeze_cnt, report.loss_pct), (0, 0));

        rx.set_watching(true);
        let requests = rx.poll_due_irequests(3, 7, 2_100);
        assert_eq!(requests.len(), 1);
        assert!(requests[0].force);
        assert_eq!(
            (requests[0].target_member, requests[0].reason),
            (7, KeyframeRequestReason::LocalRequest)
        );
        // The decoder misses the frames in between, so nothing is passed on before a keyframe,
        // and a late one is asked for again.
        for frame in 0..60u64 {
            assert!(feed(&mut rx, &p_frame, 2_133 + frame * 66).is_empty());
        }
        assert_eq!(rx.poll_due_irequests(3, 7, 6_100).len(), 1);
        // Codec parameters seen before still count: a bare keyframe is enough.
        let next = feed(&mut rx, &[0, 0, 0, 1, 0x65, 0x88, 0xaa, 0xbb], 6_200);
        assert!(next[0].is_keyframe && !next[0].prior_frames_dropped);
        assert!(rx.is_keyframe_synced());
        assert!(!feed(&mut rx, &p_frame, 6_266)[0].prior_frames_dropped);
        // The time nobody watched is no freeze, and the requests stop at the keyframe.
        let report = rx.snapshot_p2s(7, 1, 0x1c, 7_100);
        assert_eq!((report.heavy_freeze_cnt, report.light_freeze_cnt), (0, 0));
        assert!(rx.poll_due_irequests(3, 7, 8_000).is_empty());
    }

    #[test]
    fn a_keyframe_wait_ends_when_nobody_watches() {
        let mut rx = VideoStreamReceiver::new(0).with_proactive_initial_requests(6);
        let mut tx = RsmVideoPacketizer::new(7, 1);
        let p_frame = [0, 0, 0, 1, 0x41, 0x9a, 0x11, 0x22];
        // A dropped frame starts the wait, which lowers the picture size asked for.
        let _ = rx.ingest_rsm(1, &[1], 100);
        let max_size =
            |rx: &mut VideoStreamReceiver, at| rx.snapshot_p2s(7, 1, 0x1c, at).max_size_format;
        assert_eq!(max_size(&mut rx, 1_500), 6);
        rx.set_watching(false);
        assert_eq!(max_size(&mut rx, 1_600), 8);
        let _ = rx.ingest_rsm(1, &[1], 1_700);
        for packet in tx
            .packetize(VideoWireCodec::H264, &p_frame, 0, 15, 300)
            .unwrap()
        {
            let _ = rx.ingest_rsm(1, &packet, 1_800);
        }
        assert_eq!(max_size(&mut rx, 9_000), 8);
        assert!(rx.poll_due_irequests(3, 7, 9_000).is_empty());
    }

    #[test]
    fn startup_p2s_reports_defaults_and_keeps_the_window_current() {
        let mut rx = VideoStreamReceiver::new(0);
        assert!(!rx.has_rx_codec() && !rx.has_rx_media());
        let report = rx.startup_p2s(7, 0x3f9d, 1_000);
        let encoded = encode_p2s_report(1, 2, 3, &report).unwrap();
        let outer = p::decode(&encoded[1..]).unwrap();
        let inner = p::decode(p::data(&outer, 3).unwrap()).unwrap();
        // No `video_new_p2s` link entry before anything arrived.
        assert!(p::optional(&inner, 6).unwrap().is_none());
        let wrapper = p::decode(p::data(&inner, 3).unwrap()).unwrap();
        let video = p::decode(p::data(&wrapper, 1).unwrap()).unwrap();
        for (field, value) in [
            (1, 7),   // remote member
            (2, 1),   // stream
            (7, 0),   // estimated bandwidth
            (8, 500), // send and received kbps
            (9, 500),
            (10, 15), // send, received and captured fps
            (11, 15),
            (12, 15),
            (14, 0),    // loss
            (16, 8),    // picture size
            (24, 0x1c), // the peer's standard encoders
            (29, 0),    // nothing decoded
            (30, 0),    // nothing played
            (31, 0),
            (33, 0), // no freeze
        ] {
            assert_eq!(p::scalar(&video, field).unwrap(), value, "field {field}");
        }

        // A minute of startup reports, then video: the first live report covers only its own
        // second, not the whole wait.
        for second in 2..=60u64 {
            assert_eq!(rx.startup_p2s(7, 0x3f9d, second * 1_000), report);
        }
        let mut tx = RsmVideoPacketizer::new(7, 2);
        let p_frame = vec![0, 0, 0, 1, 0x41, 0x9a, 0x11, 0x22];
        for frame in 0..15u32 {
            let at = 60_000 + u64::from(frame) * 66;
            for pkt in tx
                .packetize(VideoWireCodec::H264, &p_frame, frame * 66, 15, 300)
                .unwrap()
            {
                let _ = rx.ingest_rsm(2, &pkt, at);
            }
        }
        assert!(rx.has_rx_codec() && rx.has_rx_media());
        let live = rx.snapshot_p2s(7, 1, 0x1c, 61_000);
        assert_eq!((live.decode_type, live.codec_support_mask), (9, 0x08));
        assert_eq!(live.recv_fps, 15);
    }

    #[test]
    fn startup_codec_support_offers_what_the_peer_encodes() {
        assert_eq!(startup_codec_support(0x3f9d), 0x1c);
        assert_eq!(startup_codec_support(0x3ff2), 0x10);
        assert_eq!(startup_codec_support(0x09), 0x08);
        assert_eq!(startup_codec_support(0x02), 0x02);
        assert_eq!(startup_codec_support(0), 0x02);
    }

    #[test]
    fn undecodable_media_ends_startup_but_probes_do_not() {
        let mut rx = VideoStreamReceiver::new(0);
        let mut tx = RsmVideoPacketizer::new(7, 2).with_orientation(1);
        let orientation = tx
            .build_orientation_metadata_packet(VideoWireCodec::H264, 10, 15)
            .unwrap();
        let _ = rx.ingest_rsm(2, &orientation, 10);
        assert!(!rx.has_rx_media());

        // A codec this client can't decode (`0x11`, MixVcodec1) still ends startup.
        let mut unknown = tx
            .packetize(VideoWireCodec::H264, &[0, 0, 0, 1, 0x41, 0x9a], 20, 15, 300)
            .unwrap()
            .remove(0);
        unknown[0] = 0x11;
        let _ = rx.ingest_rsm(2, &unknown, 20);
        assert!(rx.has_rx_media() && !rx.has_rx_codec());
    }

    #[test]
    fn arq_responses_fill_only_requested_gaps_and_count_once() {
        let mut rx = VideoStreamReceiver::new(0);
        let mut tx = RsmVideoPacketizer::new(7, 2)
            .with_orientation(1)
            .with_chunk_bytes(80)
            .unwrap();
        let mut p_frame = vec![0, 0, 0, 1, 0x41, 0x9a];
        p_frame.extend((0..180u16).map(|i| (i & 0xff) as u8));
        let pkts = tx
            .packetize(VideoWireCodec::H264, &p_frame, 1_000, 15, 300)
            .unwrap();
        assert_eq!(pkts.len(), 3);

        // An unrequested retransmission (nothing is missing yet) is ignored entirely.
        let unrequested = rx.ingest_rsm_arq_response(2, &pkts[0], 10);
        assert!(unrequested.frames.is_empty());

        // Packet 1 is lost; once packet 2 reveals the gap, its retransmission completes the frame.
        assert!(rx.ingest_rsm(2, &pkts[0], 20).frames.is_empty());
        assert!(rx.ingest_rsm(2, &pkts[2], 25).frames.is_empty());
        let recovered = rx.ingest_rsm_arq_response(2, &pkts[1], 80);
        assert_eq!(recovered.frames.len(), 1);
        assert!(!recovered.frames[0].prior_frames_dropped);

        // A duplicate of the same retransmission no longer matches a gap and is ignored.
        assert!(rx
            .ingest_rsm_arq_response(2, &pkts[1], 90)
            .frames
            .is_empty());
        let report = rx.snapshot_p2s(7, 1, 0x1d, 1_100);
        assert_eq!(report.recv_arq_resp_pkgs, 1);
    }

    #[test]
    fn video_tx_pacer_paces_bursts_emits_orientation_vf_and_handles_exhaustion() {
        let (tx, rx) = mpsc::channel();
        let mut pacer = VideoTxPacer::new(3, 1);

        // Build a large keyframe that splits into >= 6 packets so burst=4 spans two ticks.
        let mut big_idr = vec![0, 0, 0, 1, 0x65, 0x88];
        big_idr.extend((0..6000u16).map(|i| (i & 0xff) as u8));
        tx.send(DirectVideoTx {
            generation: 1,
            codec: VideoWireCodec::H264,
            timestamp_ms: 100,
            fps: 15,
            kbps: 500,
            annexb: big_idr.clone(),
        })
        .unwrap();

        let mut sent = Vec::new();
        let mut observed_bytes = 0usize;
        pacer
            .drain_and_pace(
                &rx,
                1,
                100,
                4,
                |b| observed_bytes += b,
                |_gen, pkt, _| {
                    sent.push(pkt.to_vec());
                    Ok(VideoTxSendAction::Sent)
                },
            )
            .unwrap();
        assert_eq!(observed_bytes, big_idr.len());
        assert_eq!(sent.len(), 4);
        assert!(pacer.has_pending_packets());

        // Drain the remaining media packets + trailing orientation virtual frame.
        pacer
            .drain_and_pace(
                &rx,
                1,
                105,
                8,
                |_| {},
                |_gen, pkt, _| {
                    sent.push(pkt.to_vec());
                    Ok(VideoTxSendAction::Sent)
                },
            )
            .unwrap();
        assert!(!pacer.has_pending_packets());
        let media_count = sent.len() - 1;
        for (idx, media_pkt) in sent[..media_count].iter().enumerate() {
            let hdr = parse_rsm_packet_header(media_pkt).unwrap();
            assert!(!hdr.is_virtual_frame);
            assert_eq!(hdr.frame_index, 1);
            assert_eq!(hdr.total_pkg_seq, (idx + 1) as u16);
            assert_eq!(hdr.pkg_seq, Some((idx + 1) as u16));
        }
        let last_hdr = parse_rsm_packet_header(sent.last().unwrap()).unwrap();
        assert!(last_hdr.is_virtual_frame);
        assert_eq!(last_hdr.virtual_frame_orientation, Some(1));
        assert_eq!(last_hdr.frame_index, 1 ^ 0x10);
        assert_eq!(last_hdr.timestamp_ms, 100);
        assert_eq!(last_hdr.total_pkg_seq, sent.len() as u16);
        assert_eq!(last_hdr.pkg_seq, None);

        // Sequence exhaustion clears pending queues and stops further sends cleanly.
        tx.send(DirectVideoTx {
            generation: 1,
            codec: VideoWireCodec::H264,
            timestamp_ms: 200,
            fps: 15,
            kbps: 500,
            annexb: vec![0, 0, 0, 1, 0x65, 0x88, 0x01, 0x02],
        })
        .unwrap();
        pacer
            .drain_and_pace(
                &rx,
                1,
                1100,
                4,
                |_| {},
                |_gen, _pkt, _| Ok(VideoTxSendAction::SequenceExhausted),
            )
            .unwrap();
        assert!(!pacer.has_pending_packets());
        let mut post_exhaust_calls = 0usize;
        tx.send(DirectVideoTx {
            generation: 1,
            codec: VideoWireCodec::H264,
            timestamp_ms: 300,
            fps: 15,
            kbps: 500,
            annexb: vec![0, 0, 0, 1, 0x65, 0x88, 0x03, 0x04],
        })
        .unwrap();
        pacer
            .drain_and_pace(
                &rx,
                1,
                1200,
                4,
                |_| {},
                |_gen, _pkt, _| {
                    post_exhaust_calls += 1;
                    Ok(VideoTxSendAction::Sent)
                },
            )
            .unwrap();
        assert_eq!(post_exhaust_calls, 0);
    }

    #[test]
    fn video_tx_pacer_failed_packetize_does_not_burn_sequence_or_emit_orphan_vf() {
        let (tx, rx) = mpsc::channel();
        let mut pacer = VideoTxPacer::new(3, 1);

        // Two invalid frames (missing Annex-B start codes) fail `packetize()`.
        for ts in [50, 80] {
            tx.send(DirectVideoTx {
                generation: 1,
                codec: VideoWireCodec::H264,
                timestamp_ms: ts,
                fps: 15,
                kbps: 500,
                annexb: vec![0xde, 0xad, 0xbe, 0xef],
            })
            .unwrap();
            let mut sent_bad = 0usize;
            pacer
                .drain_and_pace(
                    &rx,
                    1,
                    u64::from(ts),
                    4,
                    |_| panic!("failed packetize must not report a new frame"),
                    |_gen, _pkt, _| {
                        sent_bad += 1;
                        Ok(VideoTxSendAction::Sent)
                    },
                )
                .unwrap();
            assert_eq!(sent_bad, 0);
            assert!(!pacer.has_pending_packets());
        }

        // Next valid frame starts at contiguous total_pkg_seq = 1, pkg_seq = 1, frame_index = 1,
        // followed by the orientation virtual frame carrying the new frame's index and timestamp.
        tx.send(DirectVideoTx {
            generation: 1,
            codec: VideoWireCodec::H264,
            timestamp_ms: 120,
            fps: 15,
            kbps: 500,
            annexb: vec![0, 0, 0, 1, 0x65, 0x88, 0x01, 0x02],
        })
        .unwrap();
        let mut sent = Vec::new();
        pacer
            .drain_and_pace(
                &rx,
                1,
                120,
                4,
                |_| {},
                |_gen, pkt, _| {
                    sent.push(pkt.to_vec());
                    Ok(VideoTxSendAction::Sent)
                },
            )
            .unwrap();
        assert_eq!(sent.len(), 2);
        let media_hdr = parse_rsm_packet_header(&sent[0]).unwrap();
        assert!(!media_hdr.is_virtual_frame);
        assert_eq!(media_hdr.frame_index, 1);
        assert_eq!(media_hdr.timestamp_ms, 120);
        assert_eq!(media_hdr.total_pkg_seq, 1);
        assert_eq!(media_hdr.pkg_seq, Some(1));

        let vf_hdr = parse_rsm_packet_header(&sent[1]).unwrap();
        assert!(vf_hdr.is_virtual_frame);
        assert_eq!(vf_hdr.frame_index, 1 ^ 0x10);
        assert_eq!(vf_hdr.timestamp_ms, 120);
        assert_eq!(vf_hdr.total_pkg_seq, 2);
        assert_eq!(vf_hdr.pkg_seq, None);
        assert_eq!(vf_hdr.virtual_frame_orientation, Some(1));
    }

    #[test]
    fn hd_p2s_reports_1080_steps_down_to_480_and_preserves_vcodec1_lock() {
        use wechat_protocol::calls::video_packet::{
            P2S_MAX_SIZE_FORMAT_1080, P2S_MAX_SIZE_FORMAT_480,
        };
        let mut rx = VideoStreamReceiver::new(0)
            .with_max_size_formats(P2S_MAX_SIZE_FORMAT_1080, P2S_MAX_SIZE_FORMAT_480);
        let startup = rx.startup_p2s(7, 0x3fdd, 1_000);
        assert_eq!(startup.max_size_format, P2S_MAX_SIZE_FORMAT_1080);
        assert_eq!(startup.codec_support_mask, P2S_CODEC_SUPPORT_H264_H265);

        let mut tx = RsmVideoPacketizer::new(7, 1);
        let mut pkt = tx
            .packetize(
                VideoWireCodec::H264,
                &[0, 0, 0, 1, 0x41, 0x9a],
                100,
                24,
                500,
            )
            .unwrap()
            .remove(0);
        pkt[0] = VideoWireCodec::Vcodec1.wire();
        let _ = rx.ingest_rsm(1, &pkt, 1_100);
        let live = rx.snapshot_p2s(7, 1, startup_codec_support(0x3fdd), 2_000);
        assert_eq!(live.decode_type, 0);
        assert_eq!(live.codec_support_mask, P2S_CODEC_SUPPORT_VCODEC1);
        assert_eq!(live.max_size_format, P2S_MAX_SIZE_FORMAT_1080);

        // Missing keyframes step down to 480 so 720p/640p Android peers also restart their encoders.
        let recovery = rx.snapshot_p2s(7, 1, startup_codec_support(0x3fdd), 3_000);
        assert_eq!(recovery.codec_support_mask, P2S_CODEC_SUPPORT_VCODEC1);
        assert_eq!(recovery.max_size_format, P2S_MAX_SIZE_FORMAT_480);
    }

    #[test]
    fn video_tx_pacer_desktop_orientation_emits_code_2_and_roundtrips_upright() {
        use wechat_protocol::calls::video_packet::VideoRotation;

        let mut pacer = VideoTxPacer::with_orientation(3, 1, 2);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(DirectVideoTx {
            generation: 1,
            codec: VideoWireCodec::H265,
            timestamp_ms: 100,
            fps: 15,
            kbps: 500,
            annexb: vec![0, 0, 0, 1, 0x26, 0x01, 0xaa, 0xbb],
        })
        .unwrap();

        let mut sent = Vec::new();
        pacer
            .drain_and_pace(
                &rx,
                1,
                100,
                4,
                |_| {},
                |_gen, pkt, _| {
                    sent.push(pkt.to_vec());
                    Ok(VideoTxSendAction::Sent)
                },
            )
            .unwrap();
        assert_eq!(sent.len(), 2);

        let media_hdr = parse_rsm_packet_header(&sent[0]).unwrap();
        assert!(!media_hdr.is_virtual_frame);
        assert_eq!(media_hdr.orientation, 2);

        let vf_hdr = parse_rsm_packet_header(&sent[1]).unwrap();
        assert!(vf_hdr.is_virtual_frame);
        assert_eq!(vf_hdr.virtual_frame_orientation, Some(2));

        // Round-trip through RsmVideoReassembler: Frame 1 is already upright (0°) before VF arrives,
        // and subsequent frames remain upright (0°) after VF arrives (compatible with both 4.16.0 and new builds).
        let mut reassembler = RsmVideoReassembler::new();
        let RsmIngestOutcome::Frame(f1) = reassembler.ingest(&sent[0]).unwrap() else {
            panic!("expected Frame 1");
        };
        assert_eq!(f1.orientation, 2);
        assert_eq!(
            VideoRotation::from_wire(f1.orientation, false),
            VideoRotation::Deg0
        );
        assert_eq!(
            reassembler.ingest(&sent[1]).unwrap(),
            RsmIngestOutcome::Pending
        );
    }
}

#[cfg(test)]
#[path = "video_backpressure_tests.rs"]
mod backpressure_tests;
