//! Deterministic video ARQ/NACK, P2S QoS telemetry and keyframe-recovery state machines.
//!
//! All state machines in this module are I/O-free and driven by caller-supplied
//! monotonic millisecond timestamps (`now_ms: u64`) together with parsed
//! [`crate::calls::video_packet::RsmPacketHeader`] and
//! [`crate::calls::video_packet::ReassembledVideoFrame`] values. Callers own
//! UDP sockets, wall clocks, AEAD sealing (`Live96`) and codec workers.

use crate::calls::video_packet::{
    advance_seq16, encode_irequest_with_force, ReassembledVideoFrame, RsmPacketHeader,
    VideoP2sReport, VideoWireCodec, MAX_VIDEO_NACK_RANGES, P2S_MAX_SIZE_FORMAT_480,
    P2S_MAX_SIZE_FORMAT_640,
};
use std::collections::BTreeMap;

const NACK_MAX_GAP: u64 = 32;
/// Gaps further than this many packets behind the newest are forgotten. It covers
/// NACK_TRACK_MS at a few hundred packets per second, so a retransmission arriving after a
/// keyframe burst is still accepted.
const NACK_MAX_HISTORY: u64 = 256;
/// The wait before a missing packet is NACKed follows measured arrival jitter, bounded to
/// this range, as the official receiver does.
const NACK_MIN_REORDER_DELAY_MS: u64 = 20;
const NACK_MAX_REORDER_DELAY_MS: u64 = 100;
/// Official senders keep sent packets for 300 ms, so older gaps are not NACKed.
const NACK_MAX_AGE_MS: u64 = 300;
/// Gaps stay tracked a little longer so a retransmission still in flight is accepted.
const NACK_TRACK_MS: u64 = 600;
const NACK_MIN_DATAGRAM_SPACING_MS: u64 = 40;

/// Longest time received P-frames are held after an unrecovered frame loss while waiting for a
/// keyframe. Shared by the receive path, which keeps showing the last good picture, and by
/// P2S telemetry, so both agree on frames lost in the network. Frames the daemon drops from
/// its own queue are held by the receive path only.
///
/// The limit only keeps a sender that never sends one from freezing video for good. At 15 fps
/// it covers one keyframe per 64 frames (about 4.3 s), the interval seen from a phone.
pub const POST_DROP_KEYFRAME_HOLD_MS: u64 = 5000;

const DROP_IREQUEST_COOLDOWN_MS: u64 = 1200;
const LOCAL_IREQUEST_COOLDOWN_MS: u64 = 1000;
const INITIAL_IREQUEST_DELAY_MS: u64 = 500;
const INITIAL_IREQUEST_INTERVAL_MS: u64 = 1500;
const PRESYNC_P2S_INTERVAL_MS: u64 = 550;
const STEADY_P2S_INTERVAL_MS: u64 = 1000;
/// How long a stream may wait for a keyframe before P2S asks the sender for a smaller
/// picture. Official Android senders ignore `0x66` keyframe requests on their hardware
/// encoder, but restart it with a fresh IDR whenever the server changes their resolution.
const KEYFRAME_SIZE_STEP_AFTER_MS: u64 = 1200;
/// While still waiting, alternate the requested picture size this often so each change
/// prompts another encoder restart.
const KEYFRAME_SIZE_TOGGLE_MS: u64 = 4000;

#[derive(Clone, Copy, Debug)]
struct PendingNack {
    first_missing_ms: u64,
    /// Each gap is NACKed once: official senders retransmit a packet at most once.
    nacked: bool,
}

/// Tracks missing 16-bit `pkg_seq` numbers on inbound RSM video and emits bounded
/// `0x06` ARQ/NACK half-open `[start, end)` ranges after a jitter-based reorder wait.
pub struct VideoNackTracker {
    highest_seq: Option<u64>,
    missing: BTreeMap<u64, PendingNack>,
    last_datagram_sent_ms: Option<u64>,
    reorder_delay_ms: u64,
    arq_seq: u8,
    arq_recovered_total: u64,
}

impl Default for VideoNackTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoNackTracker {
    /// Create a fresh NACK tracker with empty sequence history.
    pub fn new() -> Self {
        Self {
            highest_seq: None,
            missing: BTreeMap::new(),
            last_datagram_sent_ms: None,
            reorder_delay_ms: NACK_MIN_REORDER_DELAY_MS,
            arq_seq: 0,
            arq_recovered_total: 0,
        }
    }

    /// Clear tracked sequence gaps and ARQ counters (for example on decoder reset).
    pub fn reset(&mut self) {
        self.highest_seq = None;
        self.missing.clear();
        self.last_datagram_sent_ms = None;
        self.reorder_delay_ms = NACK_MIN_REORDER_DELAY_MS;
        self.arq_seq = 0;
        self.arq_recovered_total = 0;
    }

    /// Set the reorder wait from the current packet arrival jitter, bounded to 20..=100 ms.
    pub fn set_jitter_ms(&mut self, jitter_ms: u32) {
        self.reorder_delay_ms =
            u64::from(jitter_ms).clamp(NACK_MIN_REORDER_DELAY_MS, NACK_MAX_REORDER_DELAY_MS);
    }

    /// Total number of missing packets recovered after at least one NACK attempt.
    pub fn arq_recovered_total(&self) -> u64 {
        self.arq_recovered_total
    }

    /// Number of currently tracked missing sequence numbers.
    pub fn pending_count(&self) -> usize {
        self.missing.len()
    }

    /// Observe one parsed RSM video packet header at `now_ms`.
    ///
    /// Non-media packets (`header.pkg_seq == None`, such as virtual-frame orientation
    /// metadata or padding) are ignored. Returns `true` when this packet filled a gap
    /// that had already been NACKed at least once.
    pub fn observe_header(&mut self, header: &RsmPacketHeader, now_ms: u64) -> bool {
        let Some(seq16) = header.pkg_seq else {
            return false;
        };
        self.observe_seq(seq16, now_ms)
    }

    /// Whether `pkg_seq` is a gap this tracker is still waiting for. A retransmission that
    /// does not fill such a gap was not requested and can be ignored.
    pub fn is_missing(&self, pkg_seq: u16) -> bool {
        let Some(highest) = self.highest_seq else {
            return false;
        };
        let back = (highest as u16).wrapping_sub(pkg_seq) as i16;
        back > 0
            && highest
                .checked_sub(back as u64)
                .is_some_and(|seq| self.missing.contains_key(&seq))
    }

    /// Observe one 16-bit media packet sequence (`pkg_seq`) at `now_ms`.
    ///
    /// Returns `true` when this packet resolved a previously NACKed gap.
    pub fn observe_seq(&mut self, pkg_seq: u16, now_ms: u64) -> bool {
        let Some(highest) = self.highest_seq else {
            self.highest_seq = Some(u64::from(pkg_seq));
            return false;
        };
        let delta = pkg_seq.wrapping_sub(highest as u16) as i16;
        if delta > 0 {
            let step = delta as u64;
            let new_highest = highest.wrapping_add(step);
            let gap = step.saturating_sub(1);
            if gap > 0 && gap <= NACK_MAX_GAP {
                for missing_seq in (highest + 1)..new_highest {
                    self.missing.entry(missing_seq).or_insert(PendingNack {
                        first_missing_ms: now_ms,
                        nacked: false,
                    });
                }
            } else if gap > NACK_MAX_GAP {
                // Sequence discontinuity or severe outage: drop stale entries instead of
                // flooding NACKs for an unrecoverable window.
                self.missing.clear();
            }
            self.highest_seq = Some(new_highest);
            self.missing
                .retain(|&seq, _| new_highest.saturating_sub(seq) <= NACK_MAX_HISTORY);
            false
        } else if delta < 0 {
            let back = u64::from(delta.unsigned_abs());
            if let Some(seq) = highest.checked_sub(back) {
                if let Some(entry) = self.missing.remove(&seq) {
                    if entry.nacked {
                        self.arq_recovered_total = self.arq_recovered_total.saturating_add(1);
                        return true;
                    }
                }
            }
            false
        } else {
            false
        }
    }

    /// Poll due `0x06` ARQ/NACK missing packet sequence ranges at `now_ms`.
    ///
    /// Returns `Some((request_count, ranges))`: a wrapping local count of NACK datagrams (for
    /// logs only; it is not sent) and ranges ready for [`crate::calls::video_packet::encode_video_nack`],
    /// enforcing the reorder wait, one NACK per gap and minimum datagram spacing.
    pub fn poll_due_ranges(&mut self, now_ms: u64) -> Option<(u8, Vec<(u16, u16)>)> {
        let highest = self.highest_seq?;
        // Keep entries until NACK_TRACK_MS / NACK_MAX_HISTORY so the retransmission they
        // trigger still registers as ARQ-recovered.
        self.missing.retain(|&seq, entry| {
            highest.saturating_sub(seq) <= NACK_MAX_HISTORY
                && now_ms.saturating_sub(entry.first_missing_ms) <= NACK_TRACK_MS
        });
        if self.missing.is_empty() {
            return None;
        }
        if self
            .last_datagram_sent_ms
            .is_some_and(|t| now_ms.saturating_sub(t) < NACK_MIN_DATAGRAM_SPACING_MS)
        {
            return None;
        }
        let due_seqs: Vec<u64> = self
            .missing
            .iter()
            .filter_map(|(&seq, entry)| {
                let age = now_ms.saturating_sub(entry.first_missing_ms);
                (!entry.nacked && age >= self.reorder_delay_ms && age <= NACK_MAX_AGE_MS)
                    .then_some(seq)
            })
            .collect();
        if due_seqs.is_empty() {
            return None;
        }
        let mut ranges: Vec<(u16, u16)> = Vec::new();
        let mut sent_seqs: Vec<u64> = Vec::new();
        let mut run_start = due_seqs[0];
        let mut run_end = run_start + 1;
        let mut run_members = vec![run_start];
        for &seq in &due_seqs[1..] {
            if seq == run_end && (run_end - run_start) < NACK_MAX_GAP {
                run_end += 1;
                run_members.push(seq);
            } else {
                if ranges.len() < MAX_VIDEO_NACK_RANGES {
                    ranges.push((run_start as u16, run_end as u16));
                    sent_seqs.extend_from_slice(&run_members);
                }
                run_start = seq;
                run_end = seq + 1;
                run_members.clear();
                run_members.push(seq);
            }
        }
        if ranges.len() < MAX_VIDEO_NACK_RANGES {
            ranges.push((run_start as u16, run_end as u16));
            sent_seqs.extend_from_slice(&run_members);
        }
        if ranges.is_empty() {
            return None;
        }
        for seq in sent_seqs {
            if let Some(entry) = self.missing.get_mut(&seq) {
                entry.nacked = true;
            }
        }
        self.arq_seq = self.arq_seq.wrapping_add(1);
        self.last_datagram_sent_ms = Some(now_ms);
        Some((self.arq_seq, ranges))
    }
}

/// P2S field 7 without a bandwidth estimate, as official receivers send until they have one.
/// This client doesn't measure the link's capacity. A number derived from the received bitrate
/// would keep the server from raising it, and the sender then lowers its frame rate.
const NO_BANDWIDTH_ESTIMATE: u32 = 0;

/// Sliding-window video receive/transmit telemetry accumulator feeding `0x0b` MP P2S QoS reports.
///
/// Separates received frame rate (`recv_fps`) from decodable playback rate (`play_fps`) and
/// tracks light/heavy freezes between played frames. A freeze is reported in the window whose
/// frame ended it, as official receivers do, so a window in which nothing was played has no
/// freeze figures. The first played frame, also after a window without any video, ends no freeze:
/// gaps are measured from it.
pub struct VideoP2sAccumulator {
    window_start_ms: u64,
    ever_received_video: bool,
    rx_pkts_in_window: u32,
    rx_bytes_in_window: u64,
    arq_recovered_in_window: u32,
    highest_seq: Option<u64>,
    window_base_seq: Option<u64>,
    long_loss_ewma_x100: u32,
    last_pkt_arrival_ms: Option<u64>,
    prev_pkt_gap_ms: Option<u32>,
    max_pkt_gap_ms: u32,
    jitter_ms_x16: u32,
    rx_frames_in_window: u32,
    play_frames_in_window: u32,
    last_frame_ms: Option<u64>,
    post_drop_hold_until_ms: Option<u64>,
    /// The hold ran out and P-frames are shown again; no new hold starts before a keyframe.
    resumed_without_keyframe: bool,
    light_freeze_cnt: u32,
    heavy_freeze_cnt: u32,
    light_freeze_ms: u32,
    heavy_freeze_ms: u32,
    last_rx_codec: Option<VideoWireCodec>,
    tx_bytes_in_window: u64,
    tx_frames_in_window: u32,
}

impl VideoP2sAccumulator {
    /// Create a fresh telemetry accumulator anchored at `now_ms`.
    pub fn new(now_ms: u64) -> Self {
        Self {
            window_start_ms: now_ms,
            ever_received_video: false,
            rx_pkts_in_window: 0,
            rx_bytes_in_window: 0,
            arq_recovered_in_window: 0,
            highest_seq: None,
            window_base_seq: None,
            long_loss_ewma_x100: 0,
            last_pkt_arrival_ms: None,
            prev_pkt_gap_ms: None,
            max_pkt_gap_ms: 0,
            jitter_ms_x16: 0,
            rx_frames_in_window: 0,
            play_frames_in_window: 0,
            last_frame_ms: None,
            post_drop_hold_until_ms: None,
            resumed_without_keyframe: false,
            light_freeze_cnt: 0,
            heavy_freeze_cnt: 0,
            light_freeze_ms: 0,
            heavy_freeze_ms: 0,
            last_rx_codec: None,
            tx_bytes_in_window: 0,
            tx_frames_in_window: 0,
        }
    }

    /// Reset all window counters and freeze anchors at `now_ms`.
    pub fn reset(&mut self, now_ms: u64) {
        *self = Self::new(now_ms);
    }

    /// The sender's wire codec (H.264, H.265 or Vcodec1) from the latest inbound media packet,
    /// or `None` before any.
    pub fn rx_codec(&self) -> Option<VideoWireCodec> {
        self.last_rx_codec
    }

    /// Wire codec reported in P2S `decode_type`: the sender's codec, or H.265 before any packet.
    fn decode_type(&self) -> u32 {
        u32::from(self.last_rx_codec.unwrap_or(VideoWireCodec::H265).wire())
    }

    /// Return `true` when at least one inbound video packet or frame arrived in the current window.
    pub fn has_active_window(&self) -> bool {
        self.rx_pkts_in_window > 0 || self.rx_frames_in_window > 0
    }

    /// Smoothed packet inter-arrival jitter in milliseconds.
    pub fn jitter_ms(&self) -> u32 {
        self.jitter_ms_x16 / 16
    }

    /// Record one parsed inbound RSM video packet at `now_ms`.
    ///
    /// Non-media packets (`header.pkg_seq == None`) are ignored.
    pub fn observe_packet(
        &mut self,
        header: &RsmPacketHeader,
        packet_bytes: usize,
        arq_recovered: bool,
        now_ms: u64,
    ) {
        let Some(seq16) = header.pkg_seq else {
            return;
        };
        // Track the sender's wire codec from packets: frames from Vcodec1 reach
        // `observe_frame` already rewrapped as H.264.
        if matches!(
            header.codec,
            VideoWireCodec::H264 | VideoWireCodec::H265 | VideoWireCodec::Vcodec1
        ) {
            self.last_rx_codec = Some(header.codec);
        }
        self.ever_received_video = true;
        self.rx_pkts_in_window = self.rx_pkts_in_window.saturating_add(1);
        self.rx_bytes_in_window = self.rx_bytes_in_window.saturating_add(packet_bytes as u64);
        if arq_recovered {
            self.arq_recovered_in_window = self.arq_recovered_in_window.saturating_add(1);
        }
        if let Some(prev) = self.last_pkt_arrival_ms {
            let gap_ms = u32::try_from(now_ms.saturating_sub(prev)).unwrap_or(u32::MAX);
            self.max_pkt_gap_ms = self.max_pkt_gap_ms.max(gap_ms);
            if let Some(prev_gap) = self.prev_pkt_gap_ms {
                let diff = gap_ms.abs_diff(prev_gap);
                let cur = self.jitter_ms_x16 / 16;
                self.jitter_ms_x16 = self.jitter_ms_x16.saturating_sub(cur).saturating_add(diff);
            }
            self.prev_pkt_gap_ms = Some(gap_ms);
        }
        self.last_pkt_arrival_ms = Some(now_ms);

        match self.highest_seq {
            None => {
                let seq = u64::from(seq16);
                self.highest_seq = Some(seq);
                self.window_base_seq = Some(seq);
            }
            Some(highest) => {
                let delta = seq16.wrapping_sub(highest as u16) as i16;
                if delta > 0 {
                    let step = delta as u64;
                    let new_highest = highest.wrapping_add(step);
                    self.highest_seq = Some(new_highest);
                    if step > 256 {
                        // Reset baseline across large sequence discontinuities.
                        self.window_base_seq = Some(new_highest);
                    } else if self.window_base_seq.is_none() {
                        self.window_base_seq = Some(highest);
                    }
                }
            }
        }
    }

    /// Record one reassembled inbound video frame at `now_ms`.
    ///
    /// Undecodable P-frames arriving before `keyframe_synced` or during the post-drop IDR
    /// hold window count toward network `recv_fps`, not `play_fps` or stall recovery.
    pub fn observe_frame(
        &mut self,
        frame: &ReassembledVideoFrame,
        keyframe_synced: bool,
        now_ms: u64,
    ) {
        self.ever_received_video = true;
        self.rx_frames_in_window = self.rx_frames_in_window.saturating_add(1);

        if frame.is_keyframe {
            self.post_drop_hold_until_ms = None;
            self.resumed_without_keyframe = false;
        } else if keyframe_synced && frame.prior_frames_dropped && !self.resumed_without_keyframe {
            self.post_drop_hold_until_ms
                .get_or_insert_with(|| now_ms.saturating_add(POST_DROP_KEYFRAME_HOLD_MS));
        }

        let holding_after_drop = match self.post_drop_hold_until_ms {
            Some(until) if now_ms < until => true,
            Some(_) => {
                self.post_drop_hold_until_ms = None;
                self.resumed_without_keyframe = true;
                false
            }
            None => false,
        };
        if !keyframe_synced || holding_after_drop {
            return;
        }

        self.account_freeze_ended_at(now_ms);
        self.last_frame_ms = Some(now_ms);
        self.play_frames_in_window = self.play_frames_in_window.saturating_add(1);
    }

    /// Forget the last played frame and any hold, because playing stopped on purpose: the time
    /// until the next played frame isn't a freeze.
    pub fn forget_playback(&mut self) {
        self.last_frame_ms = None;
        self.post_drop_hold_until_ms = None;
        self.resumed_without_keyframe = false;
    }

    /// Record one outbound video frame encoded into the current reporting interval.
    pub fn observe_tx_frame(&mut self, bytes: usize) {
        self.tx_bytes_in_window = self.tx_bytes_in_window.saturating_add(bytes as u64);
        self.tx_frames_in_window = self.tx_frames_in_window.saturating_add(1);
    }

    /// Count the freeze a played frame ends, if it lasted long enough to be one.
    fn account_freeze_ended_at(&mut self, now_ms: u64) {
        let Some(previous_ms) = self.last_frame_ms else {
            return;
        };
        let gap_ms = u32::try_from(now_ms.saturating_sub(previous_ms)).unwrap_or(u32::MAX);
        if gap_ms >= 500 {
            self.heavy_freeze_cnt = self.heavy_freeze_cnt.saturating_add(1);
            self.heavy_freeze_ms = self.heavy_freeze_ms.saturating_add(gap_ms);
        } else if gap_ms >= 200 {
            self.light_freeze_cnt = self.light_freeze_cnt.saturating_add(1);
            self.light_freeze_ms = self.light_freeze_ms.saturating_add(gap_ms);
        }
    }

    /// Close the current telemetry window at `now_ms`, advance window anchors and return
    /// a [`VideoP2sReport`] ready for [`crate::calls::video_packet::encode_p2s_report`].
    #[expect(clippy::too_many_lines)]
    pub fn snapshot(
        &mut self,
        remote_member: u16,
        stream_id: u8,
        conn_id: u32,
        codec_support_mask: u32,
        now_ms: u64,
    ) -> VideoP2sReport {
        let window_ms = u32::try_from(now_ms.saturating_sub(self.window_start_ms))
            .unwrap_or(u32::MAX)
            .max(1);
        let send_kbps =
            u32::try_from(self.tx_bytes_in_window.saturating_mul(8) / u64::from(window_ms))
                .unwrap_or(u32::MAX);
        let send_fps = self
            .tx_frames_in_window
            .saturating_mul(1000)
            .div_ceil(window_ms)
            .min(60);

        if !self.ever_received_video
            || (self.rx_pkts_in_window == 0 && self.rx_frames_in_window == 0)
        {
            // No inbound video packets arrived during this reporting window (either video
            // has not started or the remote camera is off/paused). Report idle instead of
            // 100% loss/heavy freeze, and clear per-stream gap
            // anchors so resuming video does not record a synthetic freeze or loss spike. The
            // post-drop hold is kept, because the receive path keeps holding too.
            self.window_start_ms = now_ms;
            self.rx_pkts_in_window = 0;
            self.rx_bytes_in_window = 0;
            self.arq_recovered_in_window = 0;
            self.highest_seq = None;
            self.window_base_seq = None;
            self.long_loss_ewma_x100 = 0;
            self.last_pkt_arrival_ms = None;
            self.prev_pkt_gap_ms = None;
            self.max_pkt_gap_ms = 0;
            self.jitter_ms_x16 = 0;
            self.rx_frames_in_window = 0;
            self.play_frames_in_window = 0;
            self.last_frame_ms = None;
            self.light_freeze_cnt = 0;
            self.heavy_freeze_cnt = 0;
            self.light_freeze_ms = 0;
            self.heavy_freeze_ms = 0;
            self.tx_bytes_in_window = 0;
            self.tx_frames_in_window = 0;
            return VideoP2sReport {
                remote_member_id: u32::from(remote_member),
                stream_id: u32::from(stream_id),
                conn_id,
                recv_data_interval_ms: 0,
                delay_ms: 0,
                est_bw_kbps: NO_BANDWIDTH_ESTIMATE,
                send_kbps,
                recv_kbps: 0,
                send_fps,
                recv_fps: 0,
                capt_fps: send_fps,
                loss_pct: 0,
                codec_support_mask,
                loss_pkts: 0,
                decode_type: self.decode_type(),
                play_fps: 0,
                play_frames: 0,
                max_size_format: P2S_MAX_SIZE_FORMAT_640,
                light_freeze_cnt: 0,
                heavy_freeze_cnt: 0,
                light_freeze_time_ratio: 0,
                heavy_freeze_time_ratio: 0,
                short_loss_pct: 0,
                long_loss_pct: 0,
                recv_pkgs: 0,
                expected_member_num: 1,
                actual_member_num: 0,
                recv_arq_resp_pkgs: 0,
            };
        }

        let recv_kbps =
            u32::try_from(self.rx_bytes_in_window.saturating_mul(8) / u64::from(window_ms))
                .unwrap_or(u32::MAX);
        let recv_fps = self
            .rx_frames_in_window
            .saturating_mul(1000)
            .div_ceil(window_ms)
            .min(60);
        let play_fps = self
            .play_frames_in_window
            .saturating_mul(1000)
            .div_ceil(window_ms)
            .min(60);

        let expected_pkts = match (self.window_base_seq, self.highest_seq) {
            (Some(base), Some(high)) if self.rx_pkts_in_window > 0 && high >= base => {
                let span = high.saturating_sub(base).saturating_add(1);
                if span <= 1024 {
                    (span as u32).max(self.rx_pkts_in_window)
                } else {
                    self.rx_pkts_in_window
                }
            }
            _ => self.rx_pkts_in_window,
        };
        let loss_pkts = expected_pkts.saturating_sub(self.rx_pkts_in_window);
        let short_loss_pct = if expected_pkts > 0 {
            loss_pkts
                .saturating_mul(100)
                .div_ceil(expected_pkts)
                .min(100)
        } else {
            0
        };
        // EWMA with alpha = 1/4 for smoothed long-term loss reporting.
        self.long_loss_ewma_x100 =
            (self.long_loss_ewma_x100 * 3 + short_loss_pct.saturating_mul(100)) / 4;
        let long_loss_pct = ((self.long_loss_ewma_x100 + 50) / 100).min(100);

        let stale_pkt_gap = self.last_pkt_arrival_ms.map_or(0, |t| {
            u32::try_from(now_ms.saturating_sub(t)).unwrap_or(u32::MAX)
        });
        let recv_data_interval_ms = self.max_pkt_gap_ms.max(stale_pkt_gap);
        let delay_ms = self.jitter_ms_x16 / 16;

        let light_ratio = self
            .light_freeze_ms
            .saturating_mul(100)
            .checked_div(window_ms)
            .unwrap_or(0)
            .min(100);
        let heavy_ratio = self
            .heavy_freeze_ms
            .saturating_mul(100)
            .checked_div(window_ms)
            .unwrap_or(0)
            .min(100);

        let report = VideoP2sReport {
            remote_member_id: u32::from(remote_member),
            stream_id: u32::from(stream_id),
            conn_id,
            recv_data_interval_ms,
            delay_ms,
            est_bw_kbps: NO_BANDWIDTH_ESTIMATE,
            send_kbps,
            recv_kbps,
            send_fps,
            recv_fps,
            capt_fps: send_fps,
            loss_pct: short_loss_pct,
            codec_support_mask,
            loss_pkts,
            decode_type: self.decode_type(),
            play_fps,
            play_frames: self.play_frames_in_window,
            max_size_format: P2S_MAX_SIZE_FORMAT_640,
            light_freeze_cnt: self.light_freeze_cnt,
            heavy_freeze_cnt: self.heavy_freeze_cnt,
            light_freeze_time_ratio: light_ratio,
            heavy_freeze_time_ratio: heavy_ratio,
            short_loss_pct,
            long_loss_pct,
            recv_pkgs: self.rx_pkts_in_window,
            expected_member_num: 1,
            actual_member_num: u32::from(self.rx_pkts_in_window > 0),
            recv_arq_resp_pkgs: self.arq_recovered_in_window,
        };

        self.window_start_ms = now_ms;
        self.rx_pkts_in_window = 0;
        self.rx_bytes_in_window = 0;
        self.arq_recovered_in_window = 0;
        self.window_base_seq = self.highest_seq.map(|h| h.saturating_add(1));
        self.max_pkt_gap_ms = 0;
        self.rx_frames_in_window = 0;
        self.play_frames_in_window = 0;
        self.light_freeze_cnt = 0;
        self.heavy_freeze_cnt = 0;
        self.light_freeze_ms = 0;
        self.heavy_freeze_ms = 0;
        self.tx_bytes_in_window = 0;
        self.tx_frames_in_window = 0;
        report
    }
}

/// Reason a video keyframe request (`0x66 IRequest`) was scheduled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyframeRequestReason {
    /// Triggered by a dropped or unrecoverable frame assembly.
    FrameDrop,
    /// Triggered by an explicit local decoder or client request.
    LocalRequest,
    /// Triggered proactively before initial keyframe synchronization completes.
    InitialSync,
}

/// One ready-to-seal `0x66 IRequest` packet produced by [`VideoKeyframePolicy`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledIRequest {
    /// Target member ID encoded in the `0x66` request payload.
    pub target_member: u16,
    /// Target video stream ID to pass to [`crate::calls::audio_packet::Live96::seal_video_rtcp`].
    pub stream_id: u8,
    /// `ullLostPointSeq` encoded into the request body.
    pub lost_point_seq: u64,
    /// Whether the `force` flag (`body[0x2c] & 1`) was set.
    pub force: bool,
    /// True when this is the companion stream-0 compatibility fallback packet.
    pub is_stream0_fallback: bool,
    /// Why this keyframe request was scheduled.
    pub reason: KeyframeRequestReason,
    /// Encoded 58-byte `0x66` `IRequest` payload ready for `Live96::seal_video_rtcp`.
    pub payload: Vec<u8>,
}

/// Stateful per-stream `0x66 IRequest` keyframe-sync and escalation policy.
///
/// Tracks codec parameter-set arrival, initial keyframe synchronization, `total_pkg_seq`
/// unwrapping, `force`-flag alternation, cooldowns, bounded local/proactive retry budgets
/// and stream-0 compatibility fallback packets.
pub struct VideoKeyframePolicy {
    connected_at_ms: u64,
    max_proactive_initial_requests: u8,
    initial_irequests_sent: u8,
    last_stream_id: Option<u8>,
    last_total_pkg_seq: Option<u64>,
    rx_video_seen: bool,
    codec_config_seen: bool,
    keyframe_seen: bool,
    irequest_streak: u32,
    last_irequest_ms: Option<u64>,
    drop_recovery_pending: bool,
    pending_local_retries: u8,
    local_target_override: Option<u16>,
    keyframe_wanted: bool,
    keyframe_wanted_since_ms: Option<u64>,
    normal_max_size_format: u32,
    recovery_max_size_format: u32,
}

impl VideoKeyframePolicy {
    /// Create a fresh keyframe recovery policy anchored at `connected_at_ms`.
    pub fn new(connected_at_ms: u64) -> Self {
        Self {
            connected_at_ms,
            max_proactive_initial_requests: 0,
            initial_irequests_sent: 0,
            last_stream_id: None,
            last_total_pkg_seq: None,
            rx_video_seen: false,
            codec_config_seen: false,
            keyframe_seen: false,
            irequest_streak: 0,
            last_irequest_ms: None,
            drop_recovery_pending: false,
            pending_local_retries: 0,
            local_target_override: None,
            keyframe_wanted: false,
            keyframe_wanted_since_ms: None,
            normal_max_size_format: P2S_MAX_SIZE_FORMAT_640,
            recovery_max_size_format: P2S_MAX_SIZE_FORMAT_480,
        }
    }

    /// Enable up to `max_attempts` proactive initial keyframe requests (used on direct video
    /// calls before the first self-contained keyframe arrives).
    pub fn with_proactive_initial_requests(mut self, max_attempts: u8) -> Self {
        self.max_proactive_initial_requests = max_attempts;
        self
    }

    /// Configure the normal and keyframe-recovery stepdown `u8MaxSizeFormat` values reported in
    /// P2S (defaults to [`P2S_MAX_SIZE_FORMAT_640`] and [`P2S_MAX_SIZE_FORMAT_480`]).
    pub fn with_max_size_formats(mut self, normal: u32, recovery: u32) -> Self {
        self.normal_max_size_format = normal;
        self.recovery_max_size_format = recovery;
        self
    }

    /// Reset per-stream synchronization and retry state while keeping proactive and size configuration.
    pub fn reset(&mut self, connected_at_ms: u64) {
        let max_proactive = self.max_proactive_initial_requests;
        let normal_size = self.normal_max_size_format;
        let recovery_size = self.recovery_max_size_format;
        *self = Self::new(connected_at_ms)
            .with_proactive_initial_requests(max_proactive)
            .with_max_size_formats(normal_size, recovery_size);
    }

    /// Drop every pending request and keyframe wait, because nobody watches the stream.
    pub fn pause(&mut self) {
        self.drop_recovery_pending = false;
        self.pending_local_retries = 0;
        self.local_target_override = None;
        self.keyframe_wanted = false;
        self.keyframe_wanted_since_ms = None;
    }

    /// Wait for a new keyframe after [`Self::pause`]. What is known about the stream stays:
    /// its ID, its sequence and that its codec parameters were seen.
    pub fn resume(&mut self) {
        self.pause();
        self.keyframe_seen = false;
        self.irequest_streak = 0;
        self.last_irequest_ms = None;
        self.initial_irequests_sent = self.max_proactive_initial_requests;
    }

    /// Last video stream ID observed on an inbound RSM video packet or completed frame.
    pub fn last_stream_id(&self) -> Option<u8> {
        self.last_stream_id
    }

    /// Latest unwrapped 64-bit `total_pkg_seq` observed on inbound RSM video packets.
    pub fn last_total_pkg_seq(&self) -> Option<u64> {
        self.last_total_pkg_seq
    }

    /// True once at least one reassembled video frame has been observed on this stream.
    pub fn has_rx_video(&self) -> bool {
        self.rx_video_seen
    }

    /// True once codec parameter sets (VPS/SPS/PPS) have been observed on this stream.
    pub fn is_codec_config_seen(&self) -> bool {
        self.codec_config_seen
    }

    /// True once both codec parameter sets and a keyframe (IDR) have been observed.
    pub fn is_keyframe_synced(&self) -> bool {
        self.keyframe_seen
    }

    /// Recommended interval (in milliseconds) between `0x0b` MP P2S QoS heartbeats.
    ///
    /// Uses a faster 550 ms cadence while video is arriving prior to initial keyframe sync, then
    /// settles to 1000 ms.
    pub fn recommended_p2s_interval_ms(&self) -> u64 {
        if self.rx_video_seen && !self.keyframe_seen {
            PRESYNC_P2S_INTERVAL_MS
        } else {
            STEADY_P2S_INTERVAL_MS
        }
    }

    /// Determine whether the next `0x66 IRequest` should set `force = true`.
    ///
    /// Before initial keyframe sync or before any packet sequence is known, forces immediately.
    /// After sync, sends an unforced request first so encoder callbacks run, then alternates
    /// forced retries to bypass sender `lost_point_seq < prev_iframe_seq` gating.
    pub fn should_force_irequest(&self) -> bool {
        !self.keyframe_seen || self.last_total_pkg_seq.is_none() || self.irequest_streak % 2 == 1
    }

    /// Observe one authenticated inbound kind-3 RSM video packet header together with its outer
    /// envelope stream ID (`opened.packed_kind & 0x0f`).
    pub fn observe_packet(&mut self, channel_stream_id: u8, header: &RsmPacketHeader) {
        self.last_stream_id = Some(channel_stream_id & 0x0f);
        self.last_total_pkg_seq =
            Some(advance_seq16(self.last_total_pkg_seq, header.total_pkg_seq));
    }

    /// Observe one reassembled video frame and update codec-config/keyframe sync flags.
    ///
    /// Returns `true` when `frame.prior_frames_dropped && !frame.is_keyframe` flagged a drop
    /// needing recovery. Any keyframe clears pending recovery retries and streaks.
    pub fn observe_frame(&mut self, frame: &ReassembledVideoFrame) -> bool {
        self.last_stream_id = Some(frame.stream_id & 0x0f);
        self.rx_video_seen = true;
        if frame.has_codec_config {
            self.codec_config_seen = true;
        }
        if frame.is_keyframe && self.codec_config_seen {
            self.keyframe_seen = true;
        }
        if frame.is_keyframe {
            self.pending_local_retries = 0;
            self.local_target_override = None;
            self.irequest_streak = 0;
            self.drop_recovery_pending = false;
            self.keyframe_wanted = !self.keyframe_seen;
            false
        } else if frame.prior_frames_dropped {
            self.drop_recovery_pending = true;
            self.keyframe_wanted = true;
            true
        } else {
            self.keyframe_wanted |= !self.keyframe_seen;
            false
        }
    }

    /// Record an unrecovered frame assembly drop or ingest error needing a keyframe request.
    pub fn note_assembly_drop(&mut self) {
        self.drop_recovery_pending = true;
        self.keyframe_wanted = true;
    }

    /// Stamp at `now_ms` when the stream started waiting for a keyframe, or clear it once a
    /// keyframe arrived. Call after each ingest pass.
    pub fn track_keyframe_wait(&mut self, now_ms: u64) {
        if self.keyframe_wanted {
            self.keyframe_wanted_since_ms.get_or_insert(now_ms);
        } else {
            self.keyframe_wanted_since_ms = None;
        }
    }

    /// `u8MaxSizeFormat` to report in P2S at `now_ms`: the configured normal size format normally;
    /// after waiting `KEYFRAME_SIZE_STEP_AFTER_MS` for a keyframe, the recovery stepdown format,
    /// alternating with the normal format every `KEYFRAME_SIZE_TOGGLE_MS` until one arrives.
    /// Each change makes the server change the sender's resolution, which restarts its encoder
    /// with a fresh IDR.
    pub fn requested_max_size_format(&self, now_ms: u64) -> u32 {
        let Some(since) = self.keyframe_wanted_since_ms else {
            return self.normal_max_size_format;
        };
        let waited = now_ms.saturating_sub(since);
        if waited < KEYFRAME_SIZE_STEP_AFTER_MS {
            return self.normal_max_size_format;
        }
        if ((waited - KEYFRAME_SIZE_STEP_AFTER_MS) / KEYFRAME_SIZE_TOGGLE_MS).is_multiple_of(2) {
            self.recovery_max_size_format
        } else {
            self.normal_max_size_format
        }
    }

    /// Queue a bounded local client/decoder keyframe request retry budget (for example `3`).
    pub fn queue_local_request(&mut self, retries: u8) {
        self.pending_local_retries = self.pending_local_retries.max(retries);
    }

    /// Queue a bounded local keyframe request targeted to `target_member` (used only for
    /// [`KeyframeRequestReason::LocalRequest`]; cleared once retries finish or a keyframe arrives).
    pub fn queue_local_request_for(&mut self, target_member: u16, retries: u8) {
        self.local_target_override = Some(target_member);
        self.pending_local_retries = self.pending_local_retries.max(retries);
    }

    /// Poll due `0x66 IRequest` packets at `now_ms`, applying cooldowns, `force` alternation
    /// and stream-0 compatibility fallbacks.
    pub fn poll_due(
        &mut self,
        local_member: u16,
        target_member: u16,
        now_ms: u64,
    ) -> Vec<ScheduledIRequest> {
        let mut out = Vec::new();

        if self.drop_recovery_pending {
            self.drop_recovery_pending = false;
            if self
                .last_irequest_ms
                .is_none_or(|t| now_ms.saturating_sub(t) >= DROP_IREQUEST_COOLDOWN_MS)
            {
                self.push_scheduled(
                    &mut out,
                    local_member,
                    target_member,
                    now_ms,
                    KeyframeRequestReason::FrameDrop,
                );
                return out;
            }
        }

        if self.pending_local_retries == 0
            && !self.keyframe_seen
            && self.initial_irequests_sent < self.max_proactive_initial_requests
            && now_ms.saturating_sub(self.connected_at_ms) >= INITIAL_IREQUEST_DELAY_MS
            && self
                .last_irequest_ms
                .is_none_or(|t| now_ms.saturating_sub(t) >= INITIAL_IREQUEST_INTERVAL_MS)
        {
            self.initial_irequests_sent = self.initial_irequests_sent.saturating_add(1);
            self.push_scheduled(
                &mut out,
                local_member,
                target_member,
                now_ms,
                KeyframeRequestReason::InitialSync,
            );
            return out;
        }

        if self.pending_local_retries > 0
            && self
                .last_irequest_ms
                .is_none_or(|t| now_ms.saturating_sub(t) >= LOCAL_IREQUEST_COOLDOWN_MS)
        {
            let local_target = self.local_target_override.unwrap_or(target_member);
            self.pending_local_retries = self.pending_local_retries.saturating_sub(1);
            if self.pending_local_retries == 0 {
                self.local_target_override = None;
            }
            self.push_scheduled(
                &mut out,
                local_member,
                local_target,
                now_ms,
                KeyframeRequestReason::LocalRequest,
            );
        }

        out
    }

    fn push_scheduled(
        &mut self,
        out: &mut Vec<ScheduledIRequest>,
        local_member: u16,
        target_member: u16,
        now_ms: u64,
        reason: KeyframeRequestReason,
    ) {
        let stream_id = self.last_stream_id.unwrap_or(1);
        let lost_point_seq = if self.keyframe_seen {
            self.last_total_pkg_seq.unwrap_or(0)
        } else {
            0
        };
        let force = self.should_force_irequest();
        out.push(ScheduledIRequest {
            target_member,
            stream_id,
            lost_point_seq,
            force,
            is_stream0_fallback: false,
            reason,
            payload: encode_irequest_with_force(
                local_member,
                target_member,
                stream_id,
                now_ms,
                lost_point_seq,
                force,
            ),
        });
        if self.irequest_streak >= 2 && self.irequest_streak.is_multiple_of(2) && stream_id != 0 {
            out.push(ScheduledIRequest {
                target_member,
                stream_id: 0,
                lost_point_seq,
                force,
                is_stream0_fallback: true,
                reason,
                payload: encode_irequest_with_force(
                    local_member,
                    target_member,
                    0,
                    now_ms,
                    lost_point_seq,
                    force,
                ),
            });
        }
        self.irequest_streak = self.irequest_streak.wrapping_add(1);
        self.last_irequest_ms = Some(now_ms);
    }
}

#[cfg(test)]
#[path = "video_qos_tests.rs"]
mod tests;
