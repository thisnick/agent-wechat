//! Direct-call audio TX pacing, jitter-buffer consumption, and silence keepalive.
use super::*;

/// Discard an unpaired half-packet only after a sustained silence gap
/// (500 ms), preserving brief 20 ms scheduling jitter without dropping
/// live speech frames in `frames_per_packet == 2` mode.
pub(super) const MAX_PENDING_PAIR_GAP_SLOTS: u64 = 25;

/// Start sending paced silence frames when no local audio arrives for
/// 100 ms (5 slots). Brief scheduling jitter stays silent so live speech
/// is never interleaved with synthetic silence.
pub(super) const SILENCE_KEEPALIVE_AFTER_SLOTS: u64 = 5;
const SILENCE_PCM_FRAME: [i16; 320] = [0; 320];

impl<H: DirectMediaHost> DirectLoop<'_, H> {
    pub(super) fn send_audio(&mut self) -> Result<()> {
        let current_generation = self.host.generation();
        if self.encoder_generation != current_generation {
            self.tx_audio_buf.clear();
            self.pending_gap_slots = 0;
            self.missing_audio_slots = 0;
            self.silence_active = false;
            self.flush_silence_half_slot();
        }
        synchronize_encoder_generation(
            &mut self.encoder,
            &mut self.encoder_generation,
            &mut self.pending,
            current_generation,
        )?;
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, item)| !self.host.frame_current(item))
        {
            self.pending = None;
            self.pending_gap_slots = 0;
            self.host.record(MediaMetric::StaleFrames, 1);
            self.encoder.reset()?;
        }
        let now = Instant::now();
        self.tx_audio_buf.drain_from(
            self.audio,
            now,
            |item| self.host.frame_current(item),
            || self.host.record(MediaMetric::StaleFrames, 1),
        );
        let skipped_before = self.pacer.skipped_slots();
        if !self.pacer.poll(self.started.elapsed())? {
            return Ok(());
        }
        let skipped_now = self.pacer.skipped_slots().saturating_sub(skipped_before);
        if skipped_now > 0 {
            if self.pending.is_some() {
                self.pending_gap_slots = self.pending_gap_slots.saturating_add(skipped_now);
                if self.pending_gap_slots >= MAX_PENDING_PAIR_GAP_SLOTS {
                    self.pending = None;
                    self.encoder.reset()?;
                    if self.rtp_sequence > 0 {
                        self.rtp_timestamp = self
                            .rtp_timestamp
                            .wrapping_add(self.pending_gap_slots.saturating_mul(320));
                    }
                    self.pending_gap_slots = 0;
                    self.missing_audio_slots = SILENCE_KEEPALIVE_AFTER_SLOTS;
                }
            } else {
                self.flush_silence_half_slot();
                if self.rtp_sequence > 0 {
                    self.rtp_timestamp = self
                        .rtp_timestamp
                        .wrapping_add(skipped_now.saturating_mul(320));
                }
                self.missing_audio_slots = self.missing_audio_slots.saturating_add(skipped_now);
            }
        }
        let item = self.tx_audio_buf.pop(
            now,
            |item| self.host.frame_current(item),
            || self.host.record(MediaMetric::StaleFrames, 1),
        );
        if let Some(item) = item {
            self.send_audio_frame(item)
        } else {
            self.fill_missing_audio_slot()
        }
    }

    pub(super) fn send_audio_frame(&mut self, item: H::Frame) -> Result<()> {
        self.pending_gap_slots = 0;
        self.missing_audio_slots = 0;
        self.silence_active = false;
        self.flush_silence_half_slot();
        synchronize_encoder_generation(
            &mut self.encoder,
            &mut self.encoder_generation,
            &mut self.pending,
            item.generation(),
        )?;
        let encoded = self.encoder.encode(item.samples())?;
        let sequence = (self.rtp_sequence & u64::from(u16::MAX)) as u16;
        let timestamp = (self.rtp_timestamp & u64::from(u32::MAX)) as u32;
        self.rtp_sequence = self.rtp_sequence.wrapping_add(1);
        self.rtp_timestamp = self.rtp_timestamp.wrapping_add(320);
        if !self.host.frame_current(&item) {
            self.host.record(
                MediaMetric::StaleFrames,
                1 + u64::from(self.pending.is_some()),
            );
            self.pending = None;
            self.encoder.reset()?;
            return Ok(());
        }
        if self.frames_per_packet == 1 {
            let conf = audio_packet::ordinary95_single(0, sequence, timestamp, &encoded)?;
            self.seal_and_submit_audio(&conf, &[&item])?;
        } else if let Some((first, first_item)) = self.pending.take() {
            if self.host.frame_current(&first_item) && self.host.frame_current(&item) {
                let conf = audio_packet::ordinary95_pair(0, sequence, timestamp, &first, &encoded)?;
                self.seal_and_submit_audio(&conf, &[&first_item, &item])?;
            } else {
                self.host.record(MediaMetric::StaleFrames, 2);
                self.encoder.reset()?;
            }
        } else {
            self.pending = Some((encoded, item));
        }
        Ok(())
    }

    fn flush_silence_half_slot(&mut self) {
        if self.silence_half_slot {
            self.silence_half_slot = false;
            if self.rtp_sequence > 0 {
                self.rtp_timestamp = self.rtp_timestamp.wrapping_add(320);
            }
        }
    }

    pub(super) fn fill_missing_audio_slot(&mut self) -> Result<()> {
        if !self.tx_audio_buf.is_priming() {
            self.host.record(MediaMetric::InputUnderruns, 1);
        }
        if self.pending.is_some() {
            self.pending_gap_slots = self.pending_gap_slots.saturating_add(1);
            if self.pending_gap_slots >= MAX_PENDING_PAIR_GAP_SLOTS {
                self.pending = None;
                self.encoder.reset()?;
                if self.rtp_sequence > 0 {
                    self.rtp_timestamp = self
                        .rtp_timestamp
                        .wrapping_add(self.pending_gap_slots.saturating_mul(320));
                }
                self.pending_gap_slots = 0;
                self.missing_audio_slots = SILENCE_KEEPALIVE_AFTER_SLOTS;
            }
            return Ok(());
        }
        if self.tx_audio_buf.is_priming() {
            self.flush_silence_half_slot();
            if self.rtp_sequence > 0 {
                self.rtp_timestamp = self.rtp_timestamp.wrapping_add(320);
            }
            return Ok(());
        }
        self.missing_audio_slots = self.missing_audio_slots.saturating_add(1);
        if self.missing_audio_slots <= SILENCE_KEEPALIVE_AFTER_SLOTS {
            if self.rtp_sequence > 0 {
                self.rtp_timestamp = self.rtp_timestamp.wrapping_add(320);
            }
            return Ok(());
        }
        self.send_silence_slot()
    }

    fn send_silence_slot(&mut self) -> Result<()> {
        if !self.host.current() {
            self.silence_half_slot = false;
            return Ok(());
        }
        if !self.silence_active {
            // Drop any encoder lookahead carried over from speech 100+ ms ago
            // so the first silence frame transmits clean silence.
            self.encoder.reset()?;
            self.silence_active = true;
        }
        if self.frames_per_packet == 1 {
            let encoded = self.encoder.encode(&SILENCE_PCM_FRAME)?;
            let sequence = (self.rtp_sequence & u64::from(u16::MAX)) as u16;
            let timestamp = (self.rtp_timestamp & u64::from(u32::MAX)) as u32;
            self.rtp_sequence = self.rtp_sequence.wrapping_add(1);
            self.rtp_timestamp = self.rtp_timestamp.wrapping_add(320);
            let conf = audio_packet::ordinary95_single(0, sequence, timestamp, &encoded)?;
            return self.seal_and_submit_audio(&conf, &[]);
        }
        if !self.silence_half_slot {
            self.silence_half_slot = true;
            return Ok(());
        }
        self.silence_half_slot = false;
        let first = self.encoder.encode(&SILENCE_PCM_FRAME)?;
        let second = self.encoder.encode(&SILENCE_PCM_FRAME)?;
        let sequence = (self.rtp_sequence.wrapping_add(1) & u64::from(u16::MAX)) as u16;
        let timestamp = (self.rtp_timestamp.wrapping_add(320) & u64::from(u32::MAX)) as u32;
        self.rtp_sequence = self.rtp_sequence.wrapping_add(2);
        self.rtp_timestamp = self.rtp_timestamp.wrapping_add(640);
        let conf = audio_packet::ordinary95_pair(0, sequence, timestamp, &first, &second)?;
        self.seal_and_submit_audio(&conf, &[])
    }

    fn seal_and_submit_audio(&mut self, conf: &[u8], frames: &[&H::Frame]) -> Result<()> {
        let datagram = self
            .channel
            .seal_audio(self.epoch, elapsed_ms(self.started), conf)?;
        if !self
            .host
            .submit(self.socket, self.endpoint, &datagram, frames)?
        {
            self.encoder.reset()?;
        }
        Ok(())
    }
}
