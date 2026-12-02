//! Opt-in shared-clock audio/video pacer for synthetic call media.
//!
//! Official WeChat receivers play audio and video independently on arrival rather
//! than aligning them by wire timestamps. When a caller opts into `shared_clock`
//! media sync on `media.attach`, this module anchors a shared wall-clock schedule
//! across both outgoing streams so matching audio and video timestamps leave the
//! daemon onto the wire together, while ordinary live calls bypass it completely.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use wechat_call_contracts::call_types::{
    CallMediaSyncMode, DEFAULT_CALL_SYNC_SKEW_MS, MAX_CALL_SYNC_SKEW_MS,
};

/// Estimated latency from releasing a 20 ms PCM frame in `CallService` until
/// the UDP loop transmits it (`TxAudioJitterBuffer` 2-frame priming + pacer).
pub(crate) const AUDIO_TX_PIPELINE_DELAY: Duration = Duration::from_millis(45);

/// Estimated transcode lead time for non-passthrough video (JPEG, H.264, or
/// rotated H.265) before frames reach the UDP video pacer.
pub(crate) const VIDEO_TRANSCODE_LEAD: Duration = Duration::from_millis(18);

/// Maximum number of queued audio frames in synced mode (8 s at 20 ms/frame,
/// matching `PcmOutput`'s byte budget).
const MAX_SYNCED_AUDIO_FRAMES: usize = 400;

/// Maximum number of queued video frames in synced mode (~10 s at 15 fps).
pub(crate) const MAX_SYNCED_VIDEO_FRAMES: usize = 150;

/// Drop synced audio frames that are already past their release deadline by more
/// than this threshold once skew absorption has hit its cap.
const AUDIO_STALE_DROP_THRESHOLD: Duration = Duration::from_millis(120);

/// Backward or huge forward jump in `pts_us` that triggers a clean re-anchor.
/// Wide enough that `MAX_CALL_SYNC_SKEW_MS` (1 s) never triggers a spurious
/// backward re-anchor, and full 8–10 s bursts never trigger a forward re-anchor.
const REANCHOR_BACKWARD_US: i128 = -3_000_000;
const REANCHOR_FORWARD_US: i128 = 12_000_000;

/// Error returned when a `media.attach` sync configuration is malformed or out of bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidMediaSyncConfig;

/// Which outgoing media stream is observing the shared clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyncStream {
    Audio,
    Video,
}

/// Validated media sync configuration negotiated on `media.attach`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaSyncConfig {
    pub mode: CallMediaSyncMode,
    pub max_skew: Duration,
}

impl MediaSyncConfig {
    pub fn from_attach(
        mode: Option<CallMediaSyncMode>,
        max_skew_ms: Option<u32>,
    ) -> Result<Option<Self>, InvalidMediaSyncConfig> {
        match (mode, max_skew_ms) {
            (None, None) => Ok(None),
            (None, Some(_)) => Err(InvalidMediaSyncConfig),
            (Some(mode), skew) => {
                let ms = skew.unwrap_or(DEFAULT_CALL_SYNC_SKEW_MS);
                if ms > MAX_CALL_SYNC_SKEW_MS {
                    return Err(InvalidMediaSyncConfig);
                }
                Ok(Some(Self {
                    mode,
                    max_skew: Duration::from_millis(u64::from(ms)),
                }))
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SyncAnchor {
    pts_us: u64,
    wire_wall: Instant,
    absorbed_skew: Duration,
}

/// Shared timeline anchoring outgoing audio and video onto the same wire clock.
#[derive(Debug)]
pub(crate) struct MediaSyncClock {
    max_skew: Duration,
    anchor: Option<SyncAnchor>,
    epoch: u64,
    audio_cleared: bool,
    video_cleared: bool,
}

impl MediaSyncClock {
    pub(crate) fn new(config: MediaSyncConfig) -> Self {
        Self {
            max_skew: config.max_skew,
            anchor: None,
            epoch: 1,
            audio_cleared: false,
            video_cleared: false,
        }
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn on_audio_cleared(&mut self) {
        self.audio_cleared = true;
        if self.video_cleared {
            self.reset();
        }
    }

    pub(crate) fn on_video_cleared(&mut self) {
        self.video_cleared = true;
        if self.audio_cleared {
            self.reset();
        }
    }

    pub(crate) fn reset(&mut self) {
        self.anchor = None;
        self.epoch = self.epoch.saturating_add(1);
        self.audio_cleared = false;
        self.video_cleared = false;
    }

    /// Observe an incoming media frame with sender timestamp `pts_us` and
    /// pipeline delay `pipeline_lead` (time from daemon release to UDP wire).
    ///
    /// Returns the clock epoch to tag this frame with. Anchors the shared clock
    /// on the first frame, re-anchors (advancing `epoch`) on timeline
    /// discontinuities, and shifts `wire_wall` later (up to `max_skew`) when
    /// one stream arrives behind the other so matching timestamps leave on the
    /// wire together.
    pub(crate) fn observe(
        &mut self,
        stream: SyncStream,
        pts_us: u64,
        now: Instant,
        pipeline_lead: Duration,
    ) -> u64 {
        match stream {
            SyncStream::Audio => self.audio_cleared = false,
            SyncStream::Video => self.video_cleared = false,
        }
        let earliest_wire = now + pipeline_lead;
        let Some(anchor) = self.anchor else {
            self.anchor = Some(SyncAnchor {
                pts_us,
                wire_wall: now + AUDIO_TX_PIPELINE_DELAY.max(pipeline_lead),
                absorbed_skew: Duration::ZERO,
            });
            return self.epoch;
        };

        // Signed elapsed wall time relative to `anchor.wire_wall` (negative while
        // `now` is still ahead of the initial anchor cushion).
        let elapsed_us: i128 = if now >= anchor.wire_wall {
            (now - anchor.wire_wall).as_micros() as i128
        } else {
            -((anchor.wire_wall - now).as_micros() as i128)
        };
        let expected_pts_us = anchor.pts_us as i128 + elapsed_us;
        let jump_us = pts_us as i128 - expected_pts_us;
        if !(REANCHOR_BACKWARD_US..=REANCHOR_FORWARD_US).contains(&jump_us) {
            self.epoch = self.epoch.saturating_add(1);
            self.anchor = Some(SyncAnchor {
                pts_us,
                wire_wall: now + AUDIO_TX_PIPELINE_DELAY.max(pipeline_lead),
                absorbed_skew: Duration::ZERO,
            });
            return self.epoch;
        }

        let Some(target_wire) = Self::wire_time_for(anchor, pts_us) else {
            // Unrepresentable Instant delta (e.g. malicious u64::MAX timestamp); re-anchor safely.
            self.epoch = self.epoch.saturating_add(1);
            self.anchor = Some(SyncAnchor {
                pts_us,
                wire_wall: now + AUDIO_TX_PIPELINE_DELAY.max(pipeline_lead),
                absorbed_skew: Duration::ZERO,
            });
            return self.epoch;
        };
        if earliest_wire > target_wire {
            let late_by = earliest_wire - target_wire;
            let remaining = self.max_skew.saturating_sub(anchor.absorbed_skew);
            let shift = late_by.min(remaining);
            if !shift.is_zero() {
                if let Some(shifted) = anchor.wire_wall.checked_add(shift) {
                    self.anchor = Some(SyncAnchor {
                        pts_us: anchor.pts_us,
                        wire_wall: shifted,
                        absorbed_skew: anchor.absorbed_skew + shift,
                    });
                }
            }
        }
        self.epoch
    }

    /// Wall-clock time at which a frame with `pts_us` and `pipeline_lead` should
    /// be released from `CallService` so it hits the UDP wire at the shared time.
    /// Returns `None` when no anchor exists or the offset is far in the past
    /// (meaning release immediately).
    pub(crate) fn release_time(&self, pts_us: u64, pipeline_lead: Duration) -> Option<Instant> {
        let anchor = self.anchor?;
        let wire_time = Self::wire_time_for(anchor, pts_us)?;
        wire_time.checked_sub(pipeline_lead)
    }

    fn wire_time_for(anchor: SyncAnchor, pts_us: u64) -> Option<Instant> {
        if pts_us >= anchor.pts_us {
            anchor
                .wire_wall
                .checked_add(Duration::from_micros(pts_us - anchor.pts_us))
        } else {
            anchor
                .wire_wall
                .checked_sub(Duration::from_micros(anchor.pts_us - pts_us))
        }
    }
}

/// One framed 20 ms s16le PCM packet tagged with its shared-clock `pts_us` and `epoch`.
#[derive(Clone, Debug)]
pub(crate) struct SyncedAudioFrame {
    pub(crate) generation: u32,
    pub(crate) epoch: u64,
    pub(crate) sequence: u64,
    pub(crate) sample_timestamp: u64,
    pub(crate) pts_us: u64,
    pub(crate) samples: Vec<i16>,
}

/// Generation-aware, timestamp-paced audio output queue used only in `shared_clock` mode.
#[derive(Debug)]
pub(crate) struct SyncedAudioQueue {
    sample_rate: u32,
    frame_samples: usize,
    frame_bytes: usize,
    frame_us: u64,
    started_generation: Option<u32>,
    generation: u32,
    sequence: u64,
    sample_timestamp: u64,
    partial: Vec<u8>,
    partial_pts_us: Option<u64>,
    frames: VecDeque<SyncedAudioFrame>,
}

impl SyncedAudioQueue {
    pub(crate) fn new(sample_rate: u32, frame_ms: u16) -> Self {
        let frame_samples = (sample_rate as usize * usize::from(frame_ms)) / 1000;
        Self {
            sample_rate,
            frame_samples,
            frame_bytes: frame_samples * 2,
            frame_us: u64::from(frame_ms) * 1_000,
            started_generation: None,
            generation: 0,
            sequence: 0,
            sample_timestamp: 0,
            partial: Vec::new(),
            partial_pts_us: None,
            frames: VecDeque::new(),
        }
    }

    pub(crate) fn start(&mut self, generation: u32, current: u32) -> Result<(), ()> {
        if generation == 0 || generation > current {
            return Err(());
        }
        if generation < current {
            return Ok(());
        }
        self.clear(current);
        self.started_generation = Some(generation);
        self.generation = generation;
        Ok(())
    }

    pub(crate) fn clear(&mut self, current: u32) {
        self.generation = current;
        self.partial.clear();
        self.partial_pts_us = None;
        self.frames.clear();
    }

    pub(crate) fn pending_bytes(&self) -> usize {
        self.frames.len() * self.frame_bytes + self.partial.len()
    }

    /// Push PCM bytes tagged with `timestamp_micros` into the synced queue.
    /// Returns `Err(true)` on queue capacity overflow and `Err(false)` on invalid/stale input.
    pub(crate) fn push(
        &mut self,
        generation: u32,
        current: u32,
        timestamp_micros: u64,
        bytes: &[u8],
        now: Instant,
        clock: &mut MediaSyncClock,
    ) -> Result<(), bool> {
        if generation == 0 || generation > current || !bytes.len().is_multiple_of(2) {
            return Err(false);
        }
        if generation < current {
            return Ok(());
        }
        if self.started_generation != Some(generation) {
            return Err(false);
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let first_pts = self.partial_pts_us.unwrap_or(timestamp_micros);
        let epoch = clock.observe(SyncStream::Audio, first_pts, now, AUDIO_TX_PIPELINE_DELAY);
        // Drop any frames belonging to an older timeline epoch before checking capacity.
        while self.frames.front().is_some_and(|f| f.epoch != epoch) {
            self.frames.pop_front();
        }
        let total_bytes = self.partial.len() + bytes.len();
        let new_frames = total_bytes / self.frame_bytes;
        if self.frames.len() + new_frames > MAX_SYNCED_AUDIO_FRAMES {
            return Err(true);
        }

        let mut offset = 0usize;
        if !self.partial.is_empty() {
            let need = self.frame_bytes - self.partial.len();
            if bytes.len() < need {
                self.partial.extend_from_slice(bytes);
                return Ok(());
            }
            self.partial.extend_from_slice(&bytes[..need]);
            let samples = bytes_to_i16(&self.partial, self.frame_samples);
            let pts_us = self.partial_pts_us.take().unwrap_or(timestamp_micros);
            self.partial.clear();
            self.enqueue_frame(generation, epoch, pts_us, samples);
            offset = need;
        }

        let remaining = &bytes[offset..];
        let full = remaining.len() / self.frame_bytes;
        let offset_us = (offset as u64 / 2) * 1_000_000 / u64::from(self.sample_rate);
        for i in 0..full {
            let start = i * self.frame_bytes;
            let chunk = &remaining[start..start + self.frame_bytes];
            let pts_us = timestamp_micros
                .saturating_add(offset_us)
                .saturating_add((i as u64).saturating_mul(self.frame_us));
            self.enqueue_frame(
                generation,
                epoch,
                pts_us,
                bytes_to_i16(chunk, self.frame_samples),
            );
        }

        let rem_start = full * self.frame_bytes;
        if rem_start < remaining.len() {
            self.partial.extend_from_slice(&remaining[rem_start..]);
            self.partial_pts_us = Some(
                timestamp_micros
                    .saturating_add(offset_us)
                    .saturating_add((full as u64).saturating_mul(self.frame_us)),
            );
        }
        Ok(())
    }

    fn enqueue_frame(&mut self, generation: u32, epoch: u64, pts_us: u64, samples: Vec<i16>) {
        let sequence = self.sequence;
        let sample_timestamp = self.sample_timestamp;
        self.sequence = self.sequence.saturating_add(1);
        self.sample_timestamp = self
            .sample_timestamp
            .saturating_add(self.frame_samples as u64);
        self.frames.push_back(SyncedAudioFrame {
            generation,
            epoch,
            sequence,
            sample_timestamp,
            pts_us,
            samples,
        });
    }

    /// Pop the next audio frame whose release time is due at `now`.
    /// Drops frames from stale generations, stale epochs, or frames past
    /// `AUDIO_STALE_DROP_THRESHOLD`.
    pub(crate) fn pop_due(
        &mut self,
        current: u32,
        now: Instant,
        clock: &MediaSyncClock,
    ) -> Option<SyncedAudioFrame> {
        if self.generation != current {
            self.clear(current);
            return None;
        }
        let current_epoch = clock.epoch();
        while let Some(front) = self.frames.front() {
            if front.generation != current || front.epoch != current_epoch {
                self.frames.pop_front();
                continue;
            }
            let Some(due) = clock.release_time(front.pts_us, AUDIO_TX_PIPELINE_DELAY) else {
                return self.frames.pop_front();
            };
            // Allow releasing up to half a tick (10 ms) early so 20 ms ticks don't
            // systematically wait an extra full 20 ms slot.
            if now + Duration::from_millis(10) < due {
                return None;
            }
            // If we have multiple queued frames and the head is already very stale
            // (after skew cap was reached), drop it to catch up.
            if self.frames.len() > 1 && now > due + AUDIO_STALE_DROP_THRESHOLD {
                self.frames.pop_front();
                continue;
            }
            return self.frames.pop_front();
        }
        None
    }
}

fn bytes_to_i16(bytes: &[u8], expected_samples: usize) -> Vec<i16> {
    let mut out = Vec::with_capacity(expected_samples);
    for pair in bytes.chunks_exact(2) {
        out.push(i16::from_le_bytes([pair[0], pair[1]]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(max_skew_ms: u32) -> MediaSyncConfig {
        MediaSyncConfig {
            mode: CallMediaSyncMode::SharedClock,
            max_skew: Duration::from_millis(u64::from(max_skew_ms)),
        }
    }

    #[test]
    fn steady_stream_holds_video_to_match_audio_pipeline_delay() {
        let mut clock = MediaSyncClock::new(cfg(400));
        let t0 = Instant::now();
        clock.observe(SyncStream::Audio, 1_000_000, t0, AUDIO_TX_PIPELINE_DELAY);
        clock.observe(SyncStream::Video, 1_000_000, t0, Duration::ZERO);

        let a_due = clock
            .release_time(1_000_000, AUDIO_TX_PIPELINE_DELAY)
            .unwrap();
        let v_due_pass = clock.release_time(1_000_000, Duration::ZERO).unwrap();
        let v_due_trans = clock.release_time(1_000_000, VIDEO_TRANSCODE_LEAD).unwrap();

        assert_eq!(a_due, t0);
        assert_eq!(v_due_pass.duration_since(t0), AUDIO_TX_PIPELINE_DELAY);
        assert_eq!(
            v_due_trans.duration_since(t0),
            AUDIO_TX_PIPELINE_DELAY - VIDEO_TRANSCODE_LEAD
        );
    }

    #[test]
    fn late_audio_shifts_anchor_so_video_waits_for_matching_audio() {
        let mut clock = MediaSyncClock::new(cfg(400));
        let t0 = Instant::now();
        // Video pts=0 arrives at t0.
        clock.observe(SyncStream::Video, 0, t0, Duration::ZERO);
        // Matching audio pts=0 arrives 200ms late at t0 + 200ms.
        let t_late = t0 + Duration::from_millis(200);
        clock.observe(SyncStream::Audio, 0, t_late, AUDIO_TX_PIPELINE_DELAY);

        // Next matching pair at pts=1.0s:
        let a_wire = clock
            .release_time(1_000_000, AUDIO_TX_PIPELINE_DELAY)
            .unwrap()
            + AUDIO_TX_PIPELINE_DELAY;
        let v_wire = clock.release_time(1_000_000, Duration::ZERO).unwrap();
        assert_eq!(a_wire, v_wire);
        assert_eq!(
            v_wire.duration_since(t0),
            Duration::from_millis(1_000 + 200) + AUDIO_TX_PIPELINE_DELAY
        );
    }

    #[test]
    fn late_video_shifts_anchor_so_audio_waits_for_matching_video() {
        let mut clock = MediaSyncClock::new(cfg(400));
        let t0 = Instant::now();
        // Audio pts=0 arrives at t0.
        clock.observe(SyncStream::Audio, 0, t0, AUDIO_TX_PIPELINE_DELAY);
        // Matching video pts=0 arrives 200ms late at t0 + 200ms.
        let t_late = t0 + Duration::from_millis(200);
        clock.observe(SyncStream::Video, 0, t_late, Duration::ZERO);

        let a_due = clock
            .release_time(1_000_000, AUDIO_TX_PIPELINE_DELAY)
            .unwrap();
        let v_due = clock.release_time(1_000_000, Duration::ZERO).unwrap();
        assert_eq!(a_due + AUDIO_TX_PIPELINE_DELAY, v_due);
        assert_eq!(v_due.duration_since(t0), Duration::from_millis(1_200));
    }

    #[test]
    fn skew_absorption_respects_max_skew_cap_even_past_500ms() {
        let mut clock = MediaSyncClock::new(cfg(150));
        let t0 = Instant::now();
        let e0 = clock.observe(SyncStream::Video, 0, t0, Duration::ZERO);
        // Audio arrives 800ms late, but cap is 150ms and must NOT trigger re-anchor.
        let e1 = clock.observe(
            SyncStream::Audio,
            0,
            t0 + Duration::from_millis(800),
            AUDIO_TX_PIPELINE_DELAY,
        );
        assert_eq!(e0, e1);
        let v_wire = clock.release_time(0, Duration::ZERO).unwrap();
        assert_eq!(
            v_wire.duration_since(t0),
            AUDIO_TX_PIPELINE_DELAY + Duration::from_millis(150)
        );
    }

    #[test]
    fn large_7s_burst_does_not_spuriously_reanchor() {
        let mut clock = MediaSyncClock::new(cfg(400));
        let t0 = Instant::now();
        let e0 = clock.observe(SyncStream::Audio, 0, t0, AUDIO_TX_PIPELINE_DELAY);
        let e1 = clock.observe(SyncStream::Video, 7_000_000, t0, Duration::ZERO);
        assert_eq!(e0, e1);
        assert_eq!(
            clock.release_time(7_000_000, Duration::ZERO).unwrap(),
            t0 + AUDIO_TX_PIPELINE_DELAY + Duration::from_secs(7)
        );
    }

    #[test]
    fn sticky_audio_clear_does_not_reset_clock_on_later_video_only_clear() {
        let mut clock = MediaSyncClock::new(cfg(400));
        let t0 = Instant::now();
        let e0 = clock.observe(SyncStream::Audio, 0, t0, AUDIO_TX_PIPELINE_DELAY);
        clock.on_audio_cleared();
        // Audio resumes normally; this must clear `audio_cleared`.
        clock.observe(
            SyncStream::Audio,
            1_000_000,
            t0 + Duration::from_secs(1),
            AUDIO_TX_PIPELINE_DELAY,
        );
        // Later video-only clear must NOT reset the active audio anchor.
        clock.on_video_cleared();
        assert_eq!(clock.epoch(), e0);
    }

    #[test]
    fn extreme_pts_reanchors_without_panicking_and_drops_prior_epoch_frames() {
        let mut clock = MediaSyncClock::new(cfg(400));
        let mut queue = SyncedAudioQueue::new(16_000, 20);
        let t0 = Instant::now();
        queue.start(1, 1).unwrap();

        queue
            .push(1, 1, 50_000_000, &[0u8; 640], t0, &mut clock)
            .unwrap();
        // Huge u64::MAX timestamp and reset back to 0 must not panic and must drop old-epoch audio.
        let _ = clock.observe(SyncStream::Video, u64::MAX, t0, Duration::ZERO);
        queue
            .push(
                1,
                1,
                0,
                &[1u8; 640],
                t0 + Duration::from_millis(50),
                &mut clock,
            )
            .unwrap();
        let popped = queue
            .pop_due(1, t0 + Duration::from_millis(50), &clock)
            .expect("new-epoch frame due immediately");
        assert_eq!(popped.pts_us, 0);
    }

    #[test]
    fn clearing_both_streams_resets_anchor_for_next_utterance() {
        let mut clock = MediaSyncClock::new(cfg(400));
        let t0 = Instant::now();
        clock.observe(SyncStream::Audio, 5_000_000, t0, AUDIO_TX_PIPELINE_DELAY);
        clock.on_audio_cleared();
        clock.on_video_cleared();

        let t1 = t0 + Duration::from_millis(500);
        clock.observe(SyncStream::Video, 0, t1, Duration::ZERO);
        assert_eq!(
            clock.release_time(0, Duration::ZERO).unwrap(),
            t1 + AUDIO_TX_PIPELINE_DELAY
        );
    }

    #[test]
    fn synced_audio_queue_paces_burst_and_clears_stale_generation() {
        let mut clock = MediaSyncClock::new(cfg(400));
        let mut queue = SyncedAudioQueue::new(16_000, 20);
        let t0 = Instant::now();
        queue.start(1, 1).unwrap();

        // Push 100ms (5 frames) at once at t0 starting at pts=0.
        let chunk = vec![0u8; 640 * 5];
        queue
            .push(1, 1, 0, &chunk, t0, &mut clock)
            .expect("push succeeds");

        // At t0 only frame 0 (pts=0) is due; frame 1 (pts=20ms) is not due yet.
        let f0 = queue.pop_due(1, t0, &clock).expect("frame 0 due");
        assert_eq!(f0.pts_us, 0);
        assert!(queue.pop_due(1, t0, &clock).is_none());

        // At t0 + 20ms frame 1 is due.
        let f1 = queue
            .pop_due(1, t0 + Duration::from_millis(20), &clock)
            .expect("frame 1 due");
        assert_eq!(f1.pts_us, 20_000);

        // Generation bump drops remaining queued frames immediately.
        assert!(queue
            .pop_due(2, t0 + Duration::from_millis(40), &clock)
            .is_none());
        assert_eq!(queue.pending_bytes(), 0);
    }
}
