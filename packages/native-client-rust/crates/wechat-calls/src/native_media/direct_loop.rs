//! The direct-call media loop: one pass receives ready datagrams, keeps video
//! requests and reports going, then sends paced audio.
use super::video_trace::DirectVideoTrace;
use super::*;
use std::{collections::VecDeque, net::SocketAddr, net::UdpSocket};
use wechat_protocol::calls::audio_packet::{LiveMediaError, MediaEpoch, OpenedPayload};

/// Discard an unpaired half-packet only after a sustained silence gap
/// (500 ms), preserving brief 20 ms scheduling jitter without dropping
/// live speech frames in `frames_per_packet == 2` mode.
const MAX_PENDING_PAIR_GAP_SLOTS: u64 = 25;

/// Everything the direct media loop reads or changes between passes. Drop order
/// does not matter for these fields: none has a `Drop` with side effects, and
/// both `Live96` instances are closed explicitly first.
pub(super) struct DirectLoop<'a, H: DirectMediaHost> {
    pub(super) host: &'a H,
    pub(super) socket: &'a UdpSocket,
    pub(super) audio: &'a Receiver<H::Frame>,
    pub(super) video: Option<&'a Receiver<DirectVideoTx>>,
    pub(super) endpoint: SocketAddr,
    pub(super) epoch: MediaEpoch,
    pub(super) started: Instant,
    pub(super) peer_idle_timeout: Duration,
    pub(super) own_member: u16,
    pub(super) connection_id: u16,
    pub(super) peer_member: u16,
    pub(super) frames_per_packet: u8,
    pub(super) video_enc_mask: u32,
    pub(super) video_enabled: bool,
    pub(super) video_trace: bool,
    pub(super) early_packets: VecDeque<Vec<u8>>,
    pub(super) buffer: [u8; 8198],
    pub(super) channel: Live96,
    pub(super) relay_qos: Live96,
    pub(super) decoder: OpusDecoder,
    pub(super) encoder: OpusEncoder,
    pub(super) encoder_generation: u32,
    pub(super) pacer: FramePacer,
    pub(super) tx_audio_buf: TxAudioJitterBuffer<H::Frame>,
    pub(super) pending: Option<(Vec<u8>, H::Frame)>,
    pub(super) pending_gap_slots: u64,
    pub(super) rtp_sequence: u64,
    pub(super) rtp_timestamp: u64,
    pub(super) rx_order: RtpOrder,
    pub(super) rx_timeline: DirectRxAudioTimeline,
    pub(super) video_rx: VideoStreamReceiver,
    pub(super) video_tx: VideoTxPacer,
    /// Outgoing video packets kept briefly so the peer's NACKs can be answered.
    pub(super) video_arq_cache: VideoArqSendCache,
    pub(super) last_p2s_tx: Option<Instant>,
    pub(super) p2s_live: bool,
    pub(super) p2s_seq: u16,
    pub(super) last_peer_activity: Instant,
    pub(super) trace: DirectVideoTrace,
    pub(super) rx_trace: RxTrace,
    pub(super) rudp_acks: RudpAckTracker,
}

impl<H: DirectMediaHost> DirectLoop<'_, H> {
    pub(super) fn run(&mut self) -> Result<()> {
        while self.host.current() {
            ensure!(
                self.last_peer_activity.elapsed() < self.peer_idle_timeout,
                "Call peer activity timed out"
            );
            // Drain multiple ready UDP datagrams per loop tick so video bursts
            // do not fall behind while still keeping audio pacing tight.
            self.receive_datagrams()?;
            if !self.host.current() {
                break;
            }
            self.rx_trace.report();
            self.update_video()?;
            if !self.host.current() {
                break;
            }
            self.send_audio()?;
        }
        Ok(())
    }

    fn receive_datagrams(&mut self) -> Result<()> {
        let mut drained = 0usize;
        while drained < 64 && self.host.current() {
            let recv_outcome = if let Some(early) = self.early_packets.pop_front() {
                let n = early.len().min(self.buffer.len());
                self.buffer[..n].copy_from_slice(&early[..n]);
                Ok((n, self.endpoint))
            } else {
                self.socket.recv_from(&mut self.buffer)
            };
            match recv_outcome {
                Ok((n, source)) if source == self.endpoint && n <= 8197 => {
                    drained += 1;
                    self.receive_datagram(n)?;
                }
                Ok(_) => {
                    drained += 1;
                    self.rx_trace.foreign();
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if drained == 0 {
                        let sleep_ms = if self.video_tx.has_pending_packets() {
                            2
                        } else {
                            5
                        };
                        thread::sleep(Duration::from_millis(sleep_ms));
                    }
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn receive_datagram(&mut self, n: usize) -> Result<()> {
        self.rx_trace.datagram(&self.buffer[..n]);
        let Ok((_magic, member)) = audio_packet::unverified_live_member(&self.buffer[..n]) else {
            self.rx_trace.bad_header(&self.buffer[..n]);
            return Ok(());
        };
        if member == 0xffff {
            self.receive_relay_qos(n);
            return Ok(());
        }
        let opened = match self.channel.open(self.epoch, &self.buffer[..n]) {
            Ok(v) => {
                if v.is_none() {
                    self.rx_trace.open_dropped();
                }
                v
            }
            Err(e) => {
                self.rx_trace.open_error(&self.buffer[..n], &e);
                if closed_channel(&e) {
                    return Err(e);
                }
                None
            }
        };
        if let Some(opened) = opened {
            // Only a fresh, authenticated packet from the selected
            // peer renews liveness. Relay traffic and bad/replayed
            // packets do not establish that the peer is still here.
            self.last_peer_activity = Instant::now();
            self.rx_trace.opened(opened.packed_kind);
            if opened.packed_kind == 0x70 {
                if let Some(reply) =
                    self.channel
                        .reply_to_probe(self.epoch, elapsed_ms(self.started), &opened)?
                {
                    self.host.submit(self.socket, self.endpoint, &reply, &[])?;
                }
            } else if matches!(opened.packed_kind & 0xf0, 0x20 | 0x60) {
                self.receive_video_payload(&opened)?;
            } else if opened.packed_kind == 0x10 {
                self.receive_audio_payload(&opened)?;
            } else if opened.packed_kind == 0x50 {
                self.acknowledge_rudp_data(&opened)?;
            } else {
                self.rx_trace
                    .other_kind(opened.packed_kind, opened.payload());
            }
        }
        Ok(())
    }

    fn receive_relay_qos(&mut self, n: usize) {
        self.rx_trace.relay();
        let Ok(Some(opened)) = self.relay_qos.open(self.epoch, &self.buffer[..n]) else {
            return;
        };
        self.rx_trace
            .relay_qos(opened.packed_kind, opened.payload());
        if opened.packed_kind != 0x30 {
            return;
        }
        let Ok(s2p) = parse_s2p(opened.payload()) else {
            return;
        };
        if self.video_trace {
            for &c in &s2p.video_commands {
                if self.trace.last_s2p != Some(c) || c.i_request_flag != 0 {
                    self.trace.last_s2p = Some(c);
                    eprintln!(
                        "[wechat-call-video] rx s2p alg={} kbps={} fps={} res={} i_period={} rs={} ireq={} codec={} stream={}",
                        c.alg,
                        c.kbps,
                        c.fps,
                        c.resolution,
                        c.i_period,
                        c.rs_level,
                        c.i_request_flag,
                        c.codec_type,
                        c.stream_id
                    );
                }
            }
        }
        if s2p.video_commands.iter().any(|c| c.i_request_flag != 0) {
            self.host.on_peer_keyframe_requested();
        }
    }

    fn receive_video_payload(&mut self, opened: &OpenedPayload) -> Result<()> {
        let Ok(kind) = classify_video_channel_payload(opened.payload()) else {
            return Ok(());
        };
        let arq_response = matches!(kind, VideoChannelPayload::ArqResponse(_));
        match kind {
            VideoChannelPayload::IRequest(req) => {
                if self.video_trace && self.trace.rx_rtcp_logged < 32 {
                    self.trace.rx_rtcp_logged += 1;
                    eprintln!(
                        "[wechat-call-video] rx ireq magic=0x{:02x} kind=0x{:02x} ext={} seq={} from={} stream={} target={} tstream={} ts={} raw={:02x?}",
                        opened.magic(),
                        opened.packed_kind,
                        opened.extension_byte(),
                        opened.sequence32(),
                        req.local_member,
                        req.local_stream_id,
                        req.target_member,
                        req.target_stream_id,
                        req.timestamp_ms,
                        opened.payload()
                    );
                }
                self.host.on_peer_keyframe_requested();
            }
            VideoChannelPayload::Nack(raw_nack) => self.answer_video_nack(opened, raw_nack)?,
            VideoChannelPayload::RsmVideo(raw) | VideoChannelPayload::ArqResponse(raw) => {
                if (opened.packed_kind & 0xf0) != 0x20 {
                    return Ok(());
                }
                self.receive_video_packet(opened, raw, arq_response)?;
            }
        }
        Ok(())
    }

    fn answer_video_nack(&mut self, opened: &OpenedPayload, raw_nack: &[u8]) -> Result<()> {
        let parsed = parse_video_nack(raw_nack).ok();
        if let Some(nack) = parsed
            .as_ref()
            .filter(|n| n.target_member == self.own_member && self.video.is_some())
        {
            let now_ms = elapsed_ms(self.started);
            let responses = self.video_arq_cache.answer(nack, 1, now_ms);
            let answered = responses.len();
            for response in responses {
                // A packet already at the size limit has no room
                // for the prefix; skip it rather than end the call.
                if let Ok(datagram) = self
                    .channel
                    .seal_video(self.epoch, now_ms, 1, true, &response)
                {
                    self.host
                        .submit(self.socket, self.endpoint, &datagram, &[])?;
                }
            }
            self.trace.arq_tx += answered as u64;
            if self.video_trace {
                eprintln!(
                    "[wechat-call-video] tx arq response count={answered} total={} ranges={:?}",
                    self.trace.arq_tx, nack.ranges
                );
            }
        }
        if self.video_trace && self.trace.rx_rtcp_logged < 32 {
            self.trace.rx_rtcp_logged += 1;
            if let Some(parsed) = parsed {
                eprintln!(
                    "[wechat-call-video] rx nack magic=0x{:02x} kind=0x{:02x} ext={} seq={} format={} from={} target={} stream={} ranges={:?} raw={:02x?}",
                    opened.magic(),
                    opened.packed_kind,
                    opened.extension_byte(),
                    opened.sequence32(),
                    parsed.format,
                    parsed.local_member,
                    parsed.target_member,
                    parsed.target_stream_id,
                    parsed.ranges,
                    raw_nack
                );
            }
        }
        Ok(())
    }

    fn receive_video_packet(
        &mut self,
        opened: &OpenedPayload,
        raw: &[u8],
        arq_response: bool,
    ) -> Result<()> {
        if self.video_trace && !self.trace.rx_video_wire_logged {
            self.trace.rx_video_wire_logged = true;
            eprintln!(
                "[wechat-call-video] rx video_wire magic=0x{:02x} kind=0x{:02x} ext={} seq={}",
                opened.magic(),
                opened.packed_kind,
                opened.extension_byte(),
                opened.sequence32()
            );
        }
        let now_ms = elapsed_ms(self.started);
        let channel_stream_id = opened.packed_kind & 0x0f;
        let batch = if arq_response {
            self.video_rx
                .ingest_rsm_arq_response(channel_stream_id, raw, now_ms)
        } else {
            self.video_rx.ingest_rsm(channel_stream_id, raw, now_ms)
        };
        self.trace.rx_pkts += 1;
        if let Some(hdr) = batch.header {
            self.trace
                .rsm_header(self.video_trace, opened, channel_stream_id, raw, &hdr);
        }
        if let Some(err) = batch.ingest_error {
            self.trace.drops += 1;
            if self.video_trace && self.trace.ingest_err_logged < 12 {
                self.trace.ingest_err_logged += 1;
                eprintln!(
                    "[wechat-call-video] rx ingest err #{}: {err:#} hdr={:02x?}",
                    self.trace.ingest_err_logged,
                    &raw[..raw.len().min(32)]
                );
            }
        } else if batch.assembly_dropped && batch.frames.is_empty() {
            self.trace.drops += 1;
        }
        for frame in batch.frames {
            if !self.host.current() {
                return Ok(());
            }
            self.trace.frame(self.video_trace, &frame);
            if frame.is_keyframe {
                // A recovery IDR (self-contained or bare, with
                // cached parameter sets prepended in media.rs)
                // satisfied any pending keyframe request from
                // earlier drops. If an initial bare IDR still
                // needs parameter sets, media.rs queues a
                // fresh local request after receive_video.
                let _ = self.host.take_local_keyframe_request();
            }
            self.host.receive_video(frame)?;
        }
        if self.video_trace && self.trace.last.elapsed() >= Duration::from_secs(2) {
            eprintln!(
                "[wechat-call-video] rx_pkts={} frames={} fec={} drops={} orient={}",
                self.trace.rx_pkts,
                self.trace.frames_ok,
                self.trace.fec_ok,
                self.trace.drops,
                self.trace.last_orient
            );
            self.trace.last = Instant::now();
        }
        Ok(())
    }

    fn receive_audio_payload(&mut self, opened: &OpenedPayload) -> Result<()> {
        let parsed = audio_packet::parse_ordinary95(opened.payload());
        match &parsed {
            Ok(primary) => self.rx_trace.audio_parsed(opened.payload(), primary),
            Err(error) => self.rx_trace.audio_unparsed(opened.payload(), error),
        }
        let Ok(primary) = parsed else {
            return Ok(());
        };
        let primary_count = primary.primaries.len();
        let admission =
            match self
                .rx_order
                .admit(primary.last_sequence, primary.last_timestamp, primary_count)
            {
                Ok(admission) => Some(admission),
                Err(_) => {
                    self.host.record(MediaMetric::InvalidOrder, 1);
                    self.rx_trace.order_rejected();
                    None
                }
            };
        let Some(admission) = admission else {
            return Ok(());
        };
        self.host
            .record(MediaMetric::SkippedFrames, admission.skip as u64);
        self.host
            .record(MediaMetric::Gaps, u64::from(admission.gap));
        let offsets = self.rx_timeline.admit_offsets(
            primary_count,
            admission.skip,
            admission.gap,
            elapsed_ms(self.started),
            Instant::now(),
        );
        for (packet, sample_offset) in primary
            .primaries
            .into_iter()
            .skip(admission.skip)
            .zip(offsets)
        {
            if !self.host.current() {
                return Ok(());
            }
            let pcm = match self.decoder.decode(packet) {
                Ok(pcm) => pcm,
                Err(error) => {
                    self.rx_trace.decode_error(packet, &error);
                    return Err(error.into());
                }
            };
            if !self.host.current() {
                return Ok(());
            }
            self.host.receive_pcm_at(sample_offset, &pcm)?;
            if !self.host.current() {
                return Ok(());
            }
            self.host.record(MediaMetric::DeliveredFrames, 1);
            self.rx_trace.pcm(&pcm);
        }
        Ok(())
    }

    fn acknowledge_rudp_data(&mut self, opened: &OpenedPayload) -> Result<()> {
        // Acknowledge in-band RUDP data so the peer stops
        // retransmitting it; the payloads are not interpreted.
        if let Ok(Some(data)) = rudp::parse_rudp_data(opened.payload()) {
            self.rx_trace.rudp_data(&data);
            if let Some(acked) = self.rudp_acks.record(data.stream_id, data.pkt_num) {
                // Official clients stamp RUDP packets with wall-clock
                // milliseconds, as in relay check-in.
                if let Ok(feedback) = rudp::encode_rudp_feedback(
                    super::super::relay::epoch_ms32(),
                    data.stream_id,
                    acked,
                    self.peer_member,
                ) {
                    if let Ok(Some(datagram)) =
                        self.channel
                            .seal_rudp(self.epoch, elapsed_ms(self.started), &feedback)
                    {
                        if self
                            .host
                            .submit(self.socket, self.endpoint, &datagram, &[])?
                        {
                            self.rx_trace.rudp_ack(data.stream_id, acked);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn update_video(&mut self) -> Result<()> {
        let watching = self.host.watches_video(self.peer_member);
        if watching != self.video_rx.is_watching() {
            self.video_rx.set_watching(watching);
            // Report the change at once.
            self.last_p2s_tx = None;
            if self.video_trace {
                eprintln!("[wechat-call-video] watching={watching}");
            }
        }
        if self.video_enabled || self.video_rx.last_stream_id().is_some() {
            let video_now = Instant::now();
            let now_ms = elapsed_ms(self.started);
            let rx_stream_id = self.video_rx.last_stream_id().unwrap_or(1);
            self.send_due_nack(now_ms, rx_stream_id);
            if let Some(member) = self.host.take_local_keyframe_request() {
                // Arm a small bounded retry budget (3 attempts at 1000 ms) so an
                // attach-time or client-triggered keyframe request survives single
                // UDP loss and alternates normal/forced escalation; cancelled
                // immediately once a self-contained IDR arrives.
                self.video_rx.queue_local_keyframe_request_for(member, 3);
            }
            self.send_due_irequests(now_ms);
            if self.video_enabled {
                self.send_due_p2s(watching, video_now, now_ms);
            }
            if let Some(video_rx_ch) = self.video {
                // Pace multi-packet keyframes across loop ticks to avoid UDP micro-burst loss.
                let refresh = self.video_tx.drain_and_pace(
                    video_rx_ch,
                    self.host.video_generation(),
                    now_ms,
                    4,
                    |bytes| self.video_rx.observe_tx_frame(bytes),
                    |pkt_gen, pkt, retry| {
                        if !self.host.current() || self.host.video_generation() != pkt_gen {
                            return Ok(VideoTxSendAction::StaleGeneration);
                        }
                        let sent_ms = elapsed_ms(self.started);
                        submit_video(
                            &mut self.video_arq_cache,
                            pkt,
                            sent_ms,
                            retry,
                            || self.channel.seal_video(self.epoch, sent_ms, 1, true, pkt),
                            |datagram| self.host.submit(self.socket, self.endpoint, datagram, &[]),
                        )
                    },
                )?;
                if refresh {
                    self.host.on_peer_keyframe_requested();
                }
            }
        }
        Ok(())
    }

    fn send_due_nack(&mut self, now_ms: u64, rx_stream_id: u8) {
        let Some((arq_seq, ranges)) = self.video_rx.poll_due_nack(now_ms) else {
            return;
        };
        let nack = encode_video_nack(self.own_member, self.peer_member, rx_stream_id, &ranges);
        let Ok(datagram) = self
            .channel
            .seal_video_nack(self.epoch, now_ms, rx_stream_id, &nack)
        else {
            return;
        };
        let _ = self.host.submit(self.socket, self.endpoint, &datagram, &[]);
        if self.video_trace && self.trace.nack_tx_logged < 64 {
            self.trace.nack_tx_logged += 1;
            if self.trace.nack_tx_logged <= 4 {
                eprintln!(
                    "[wechat-call-video] tx nack #{} seq={arq_seq} stream={rx_stream_id} target={} ranges={ranges:?} magic=0x{:02x} hdr={:02x?}",
                    self.trace.nack_tx_logged,
                    self.peer_member,
                    datagram.first().copied().unwrap_or(0),
                    &datagram[..datagram.len().min(21)]
                );
            } else {
                eprintln!(
                    "[wechat-call-video] tx nack #{} seq={arq_seq} stream={rx_stream_id} target={} ranges={ranges:?}",
                    self.trace.nack_tx_logged, self.peer_member
                );
            }
        }
    }

    fn send_due_irequests(&mut self, now_ms: u64) {
        for req in self
            .video_rx
            .poll_due_irequests(self.own_member, self.peer_member, now_ms)
        {
            let Ok(datagram) =
                self.channel
                    .seal_video_rtcp(self.epoch, now_ms, req.stream_id, &req.payload)
            else {
                break;
            };
            let _ = self.host.submit(self.socket, self.endpoint, &datagram, &[]);
            if self.video_trace {
                let base_reason = match req.reason {
                    KeyframeRequestReason::FrameDrop => "drop",
                    KeyframeRequestReason::LocalRequest => "local",
                    KeyframeRequestReason::InitialSync => "initial",
                };
                if req.is_stream0_fallback {
                    eprintln!(
                        "[wechat-call-video] tx ireq reason={base_reason}_s0 stream=0 target={} lost_seq={} force={}",
                        req.target_member, req.lost_point_seq, req.force
                    );
                } else if self.trace.tx_ireq_wire_logged < 4 {
                    self.trace.tx_ireq_wire_logged += 1;
                    eprintln!(
                        "[wechat-call-video] tx ireq reason={base_reason} stream={} target={} lost_seq={} force={} wire_hdr={:02x?} req={:02x?}",
                        req.stream_id,
                        req.target_member,
                        req.lost_point_seq,
                        req.force,
                        &datagram[..datagram.len().min(21)],
                        &req.payload
                    );
                } else {
                    eprintln!(
                        "[wechat-call-video] tx ireq reason={base_reason} stream={} target={} lost_seq={} force={}",
                        req.stream_id, req.target_member, req.lost_point_seq, req.force
                    );
                }
            }
        }
    }

    fn send_due_p2s(&mut self, watching: bool, video_now: Instant, now_ms: u64) {
        let p2s_interval = Duration::from_millis(self.video_rx.recommended_p2s_interval_ms());
        // Report from the start, as official receivers do: a sender may send no
        // video until the receiver has reported. Once a packet shows the sender's
        // codec, only that codec is offered, and packets, not decoded frames, keep
        // reports going so P2S drives keyframe recovery while nothing decodes.
        let live = self.video_rx.has_rx_codec();
        if live && !self.p2s_live {
            self.p2s_live = true;
            self.last_p2s_tx = None;
        }
        let startup = !live && !self.video_rx.has_rx_media() && self.host.wants_peer_video();
        let due = (live || startup) && self.last_p2s_tx.is_none_or(|t| t.elapsed() >= p2s_interval);
        if !due {
            return;
        }
        let report = if live {
            self.video_rx.snapshot_p2s(
                self.peer_member,
                u32::from(self.connection_id),
                crate::video_stream::startup_codec_support(self.video_enc_mask),
                now_ms,
            )
        } else {
            self.video_rx
                .startup_p2s(self.peer_member, self.video_enc_mask, now_ms)
        };
        let scene = if watching {
            P2S_SCENE_NORMAL
        } else {
            P2S_SCENE_FLOATING
        };
        let Ok(p2s) = encode_p2s_report_in_scene(self.p2s_seq, 2, self.own_member, &report, scene)
        else {
            return;
        };
        let sent_seq = self.p2s_seq;
        self.p2s_seq = self.p2s_seq.wrapping_add(1);
        let Ok(datagram) = self.channel.seal_qos_p2s(self.epoch, now_ms, &p2s) else {
            return;
        };
        let _ = self.host.submit(self.socket, self.endpoint, &datagram, &[]);
        self.last_p2s_tx = Some(video_now);
        if self.video_trace
            && (report.loss_pct > 0
                || report.heavy_freeze_cnt > 0
                || report.light_freeze_cnt > 0
                || (report.recv_fps > 0 && report.play_frames == 0)
                || report.recv_arq_resp_pkgs > 0
                || sent_seq.is_multiple_of(2))
        {
            eprintln!(
                "[wechat-call-video] tx p2s seq={sent_seq} peer={} stream={} codec={} mask={:#x} size={} rx_kbps={} est_bw={} rx_fps={} play_fps={} loss={}%({}pkts,long={}%) arq={} freeze=L{}/{}%,H{}/{}% gap={}ms",
                report.remote_member_id,
                report.stream_id,
                report.decode_type,
                report.codec_support_mask,
                report.max_size_format,
                report.recv_kbps,
                report.est_bw_kbps,
                report.recv_fps,
                report.play_fps,
                report.loss_pct,
                report.loss_pkts,
                report.long_loss_pct,
                report.recv_arq_resp_pkgs,
                report.light_freeze_cnt,
                report.light_freeze_time_ratio,
                report.heavy_freeze_cnt,
                report.heavy_freeze_time_ratio,
                report.recv_data_interval_ms
            );
        }
    }

    fn send_audio(&mut self) -> Result<()> {
        let current_generation = self.host.generation();
        if self.encoder_generation != current_generation {
            self.tx_audio_buf.clear();
            self.pending_gap_slots = 0;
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
        if self.rtp_sequence > 0 && skipped_now > 0 {
            if self.pending.is_some() {
                self.pending_gap_slots = self.pending_gap_slots.saturating_add(skipped_now);
                if self.pending_gap_slots >= MAX_PENDING_PAIR_GAP_SLOTS {
                    self.pending = None;
                    self.encoder.reset()?;
                    self.rtp_timestamp = self
                        .rtp_timestamp
                        .saturating_add(self.pending_gap_slots.saturating_mul(320));
                    self.pending_gap_slots = 0;
                }
            } else {
                self.rtp_timestamp = self
                    .rtp_timestamp
                    .saturating_add(skipped_now.saturating_mul(320));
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

    fn send_audio_frame(&mut self, item: H::Frame) -> Result<()> {
        self.pending_gap_slots = 0;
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
            let datagram = self
                .channel
                .seal_audio(self.epoch, elapsed_ms(self.started), &conf)?;
            if !self
                .host
                .submit(self.socket, self.endpoint, &datagram, &[&item])?
            {
                self.encoder.reset()?;
            }
        } else if let Some((first, first_item)) = self.pending.take() {
            if self.host.frame_current(&first_item) && self.host.frame_current(&item) {
                let conf = audio_packet::ordinary95_pair(0, sequence, timestamp, &first, &encoded)?;
                let datagram =
                    self.channel
                        .seal_audio(self.epoch, elapsed_ms(self.started), &conf)?;
                if !self.host.submit(
                    self.socket,
                    self.endpoint,
                    &datagram,
                    &[&first_item, &item],
                )? {
                    self.encoder.reset()?;
                }
            } else {
                self.host.record(MediaMetric::StaleFrames, 2);
                self.encoder.reset()?;
            }
        } else {
            self.pending = Some((encoded, item));
        }
        Ok(())
    }

    fn fill_missing_audio_slot(&mut self) -> Result<()> {
        if self.pending.is_some() {
            self.pending_gap_slots = self.pending_gap_slots.saturating_add(1);
            if self.pending_gap_slots >= MAX_PENDING_PAIR_GAP_SLOTS {
                self.pending = None;
                self.encoder.reset()?;
                if self.rtp_sequence > 0 {
                    self.rtp_timestamp = self
                        .rtp_timestamp
                        .saturating_add(self.pending_gap_slots.saturating_mul(320));
                }
                self.pending_gap_slots = 0;
            }
        } else if self.rtp_sequence > 0 {
            self.rtp_timestamp = self.rtp_timestamp.saturating_add(320);
        }
        if !self.tx_audio_buf.is_priming() {
            self.host.record(MediaMetric::InputUnderruns, 1);
        }
        Ok(())
    }
}

/// True when a failed `open` closed the channel: the generation changed, or a
/// nonce was reused against it. No later packet can open, so the loop ends.
fn closed_channel(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<LiveMediaError>()
        .is_some_and(|cause| cause.closes_channel())
}

// A retransmission request must not bypass a blocked original send.
fn submit_video(
    cache: &mut VideoArqSendCache,
    packet: &[u8],
    now_ms: u64,
    retry: Option<Vec<u8>>,
    seal: impl FnOnce() -> Result<Vec<u8>>,
    send: impl FnOnce(&[u8]) -> Result<bool>,
) -> Result<VideoTxSendAction> {
    let action = VideoTxSendAction::submit(retry, seal, send)?;
    if matches!(action, VideoTxSendAction::Sent) {
        cache.record_sent(packet, now_ms);
    }
    Ok(action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::calls::audio_packet::LiveMediaError::*;

    #[test]
    fn video_retry_becomes_retransmittable_only_after_submission() {
        use wechat_protocol::calls::video_packet::{parse_rsm_packet_header, VideoWireCodec};
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(DirectVideoTx {
            generation: 1,
            codec: VideoWireCodec::H264,
            timestamp_ms: 10,
            fps: 15,
            kbps: 3500,
            annexb: vec![0, 0, 0, 1, 0x65, 0x88, 1, 2],
        })
        .unwrap();
        let mut pacer = VideoTxPacer::new(3, 1);
        let mut cache = VideoArqSendCache::new();
        let mut original = Vec::new();
        for (now, submitted) in [(10, false), (20, true)] {
            pacer
                .drain_and_pace(
                    &rx,
                    1,
                    now,
                    1,
                    |_| {},
                    |_, packet, retry| {
                        submit_video(
                            &mut cache,
                            packet,
                            now,
                            retry,
                            || {
                                assert!(original.is_empty());
                                original = packet.to_vec();
                                Ok(vec![42])
                            },
                            |datagram| {
                                assert_eq!(datagram, [42]);
                                Ok(submitted)
                            },
                        )
                    },
                )
                .unwrap();
            let seq = parse_rsm_packet_header(&original).unwrap().pkg_seq.unwrap();
            let nack = parse_video_nack(&encode_video_nack(1, 0, 1, &[(seq, seq.wrapping_add(1))]))
                .unwrap();
            let replies = cache.answer(&nack, 1, now);
            if submitted {
                assert_eq!(replies.len(), 1);
                assert_eq!(&replies[0][1..], original);
            } else {
                assert!(replies.is_empty());
            }
        }
    }

    #[test]
    fn only_causes_that_closed_the_channel_end_the_loop() {
        // The same errors the loop ended on when it looked for "nonce" or
        // "generation" in the message.
        for (cause, ends) in [
            (GenerationClosed, true),
            (NonceConflict, true),
            (CrossDirectionNonceReuse, true),
            (AuthenticationFailed, false),
            (RoomOrMemberMismatch, false),
            (ProtectedMemberMismatch, false),
            (UnsupportedFamilyOrExtension, false),
        ] {
            assert_eq!(closed_channel(&anyhow::Error::new(cause)), ends, "{cause}");
            let wrapped = anyhow::Error::new(cause).context("open media packet");
            assert_eq!(closed_channel(&wrapped), ends, "{cause}");
        }
        // Untyped failures, such as a packet too short for a Live header, are dropped.
        let untyped = anyhow::anyhow!("Unsupported Live media packet shape");
        assert!(!closed_channel(&untyped));
    }

    struct TestFrame(Vec<i16>);
    impl DirectAudioFrame for TestFrame {
        fn generation(&self) -> u32 {
            1
        }
        fn samples(&self) -> &[i16] {
            &self.0
        }
    }

    struct RecordingHost {
        sent: std::sync::Mutex<Vec<Vec<u8>>>,
    }
    impl DirectMediaHost for RecordingHost {
        type Frame = TestFrame;
        fn current(&self) -> bool {
            true
        }
        fn generation(&self) -> u32 {
            1
        }
        fn frame_current(&self, _frame: &Self::Frame) -> bool {
            true
        }
        fn connected(&self) -> Result<()> {
            Ok(())
        }
        fn receive_pcm(&self, _samples: &[i16]) -> Result<()> {
            Ok(())
        }
        fn record(&self, _metric: MediaMetric, _count: u64) {}
        fn submit(
            &self,
            _socket: &UdpSocket,
            _endpoint: SocketAddr,
            packet: &[u8],
            _frames: &[&Self::Frame],
        ) -> Result<bool> {
            self.sent.lock().unwrap().push(packet.to_vec());
            Ok(true)
        }
        fn allow_legacy_wrap(&self) -> bool {
            true
        }
    }

    #[test]
    fn direct_audio_send_wraps_rtp_sequence_and_timestamp_preserving_gap_tracking() {
        let epoch = MediaEpoch {
            account_generation: 1,
            logout_epoch: 0,
            call_generation: 1,
            key_generation: 1,
        };
        let mut channel = Live96::new(
            [7; 32],
            77,
            MediaContext {
                room_id: 42,
                own_member: 0,
                peer_member: 1,
                connection_id: 1,
            },
            epoch,
        )
        .unwrap();
        channel
            .authorize_transmit(epoch, TransmitScope::LegacyRelayAudio { key_generation: 1 })
            .unwrap();
        channel.set_allow_legacy_wrap(true);
        let relay_qos = Live96::new_relay_qos([7; 32], 77, 42, 0, 1, epoch).unwrap();
        let format = AudioFormat::new(16000, 1, 20).unwrap();
        let host = RecordingHost {
            sent: std::sync::Mutex::new(Vec::new()),
        };
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let endpoint = socket.local_addr().unwrap();
        let (_tx, audio_rx) = std::sync::mpsc::channel::<TestFrame>();
        let started = Instant::now();
        let mut loop_state = DirectLoop {
            host: &host,
            socket: &socket,
            audio: &audio_rx,
            video: None,
            endpoint,
            epoch,
            started,
            peer_idle_timeout: Duration::from_secs(30),
            own_member: 0,
            connection_id: 1,
            peer_member: 1,
            frames_per_packet: 1,
            video_enc_mask: 0,
            video_enabled: false,
            video_trace: false,
            early_packets: VecDeque::new(),
            buffer: [0u8; 8198],
            channel,
            relay_qos,
            decoder: OpusDecoder::new(format).unwrap(),
            encoder: OpusEncoder::new(format, 20_000).unwrap(),
            encoder_generation: 1,
            pacer: FramePacer::new(format, Duration::ZERO),
            tx_audio_buf: TxAudioJitterBuffer::new(),
            pending: None,
            pending_gap_slots: 0,
            rtp_sequence: u64::from(u16::MAX - 1),
            rtp_timestamp: u64::from(u32::MAX) - 319,
            rx_order: RtpOrder::new(),
            rx_timeline: DirectRxAudioTimeline::new(),
            video_rx: VideoStreamReceiver::new(0),
            video_tx: VideoTxPacer::new(0, 1),
            video_arq_cache: VideoArqSendCache::new(),
            last_p2s_tx: None,
            p2s_live: false,
            p2s_seq: 1,
            last_peer_activity: Instant::now(),
            trace: video_trace::DirectVideoTrace::new(Instant::now()),
            rx_trace: RxTrace::from_env(),
            rudp_acks: RudpAckTracker::default(),
        };

        // Send 65534, 65535 -> rtp_sequence == 65536 (wire seq16 == 0).
        loop_state
            .send_audio_frame(TestFrame(vec![100; 320]))
            .unwrap();
        loop_state
            .send_audio_frame(TestFrame(vec![200; 320]))
            .unwrap();
        // A missing slot right at the wrap boundary must still advance rtp_timestamp (+320).
        loop_state.fill_missing_audio_slot().unwrap();
        loop_state
            .send_audio_frame(TestFrame(vec![300; 320]))
            .unwrap();
        loop_state
            .send_audio_frame(TestFrame(vec![400; 320]))
            .unwrap();

        let mut peer_rx = Live96::new_legacy_receive_only(
            [7; 32],
            77,
            MediaContext {
                room_id: 42,
                own_member: 1,
                peer_member: 0,
                connection_id: 1,
            },
            epoch,
        )
        .unwrap();
        let sent = host.sent.lock().unwrap();
        assert_eq!(sent.len(), 4);
        let parsed: Vec<(u16, u32)> = sent
            .iter()
            .map(|pkt| {
                let opened = peer_rx.open(epoch, pkt).unwrap().unwrap();
                let audio = audio_packet::parse_ordinary95(opened.payload()).unwrap();
                (audio.last_sequence, audio.last_timestamp)
            })
            .collect();
        assert_eq!(
            parsed,
            [
                (65534, u32::MAX - 319),
                (65535, 0),
                (0, 640), // +320 from slot 65535 and +320 from fill_missing_audio_slot
                (1, 960),
            ]
        );
    }
}
