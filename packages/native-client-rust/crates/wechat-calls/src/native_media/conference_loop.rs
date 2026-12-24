//! The conference media loop: one pass follows the roster, sends the uplink and
//! video requests, then receives ready datagrams.
use super::*;
use std::collections::{BTreeSet, VecDeque};
use wechat_protocol::calls::video_packet::{ReassembledVideoFrame, VideoP2sReport};

/// Everything the conference media loop changes and reports. Fields drop in
/// declaration order, so they are listed in the reverse of their creation order
/// to drop as the locals they replaced did.
pub(super) struct ConferenceLoop<'a, H: ConferenceMediaHost> {
    pub(super) trace: ConferenceVideoTrace,
    pub(super) video_trace: bool,
    pub(super) video_enabled: bool,
    pub(super) unsent_freezes: UnsentFreezes,
    pub(super) p2s_seq: u16,
    pub(super) last_p2s_tx: Option<Instant>,
    pub(super) unattributed: BTreeMap<u16, Receiver>,
    pub(super) receivers: BTreeMap<u16, BoundConferenceReceiver>,
    pub(super) active_signal_bins: BTreeMap<u32, BTreeSet<u16>>,
    pub(super) seen_remote: bool,
    pub(super) output_generation: u32,
    pub(super) source_permits: Vec<H::Frame>,
    pub(super) tx_audio_buf: TxAudioJitterBuffer<H::Frame>,
    pub(super) app_sender: Option<ConferenceSender>,
    pub(super) sender: Option<tone::Tone>,
    pub(super) stage: &'static str,
    pub(super) epoch: MediaEpoch,
    pub(super) started: Instant,
    pub(super) report: ConferenceMediaReport,
    pub(super) host: &'a H,
    pub(super) selected: &'a SelectedRelay,
    pub(super) roster: &'a Mutex<ConferenceRoster>,
    pub(super) stop: &'a AtomicBool,
    pub(super) options: ConferenceMediaOptions,
    pub(super) audio: Option<&'a std::sync::mpsc::Receiver<H::Frame>>,
    pub(super) video: Option<&'a std::sync::mpsc::Receiver<DirectVideoTx>>,
}

/// The relay socket and what the loop keeps between passes once it is ready,
/// listed in the reverse of their creation order like [`ConferenceLoop`].
struct ConferenceRelay {
    buffer: [u8; 8198],
    cached_members: Vec<ConferenceMember>,
    last_revision: Option<u64>,
    observation_deadline: Option<Instant>,
    video_tx: VideoTxPacer,
    ready_at: Instant,
    application_connected: bool,
    early_packets: VecDeque<Vec<u8>>,
    socket: UdpSocket,
    relay_qos: Live96,
}

/// Counters behind the opt-in `WX_CALL_VIDEO_TRACE=1` lines of a conference.
pub(super) struct ConferenceVideoTrace {
    last_s2p: Option<VideoS2pCommand>,
    frames_ok: u64,
    kf_logged: u32,
    drop_logged: u32,
    fec_logged: u32,
    nack_tx_logged: u32,
    rudp_acks: u32,
    last: Instant,
    total_fec: u64,
    total_drops: u64,
}

impl ConferenceVideoTrace {
    pub(super) fn new(last: Instant) -> Self {
        Self {
            last_s2p: None,
            frames_ok: 0,
            kf_logged: 0,
            drop_logged: 0,
            fec_logged: 0,
            nack_tx_logged: 0,
            rudp_acks: 0,
            last,
            total_fec: 0,
            total_drops: 0,
        }
    }

    fn frame(&mut self, video_trace: bool, member: u16, video_frame: &ReassembledVideoFrame) {
        self.frames_ok += 1;
        if video_frame.fec_recovered {
            self.total_fec += 1;
        }
        if video_frame.prior_frames_dropped {
            self.total_drops += 1;
        }
        if video_trace
            && (self.frames_ok <= 15
                || (video_frame.is_keyframe && self.kf_logged < 32)
                || (video_frame.fec_recovered && self.fec_logged < 16)
                || (video_frame.prior_frames_dropped && self.drop_logged < 24))
        {
            if video_frame.is_keyframe {
                self.kf_logged = self.kf_logged.saturating_add(1);
            }
            if video_frame.fec_recovered {
                self.fec_logged = self.fec_logged.saturating_add(1);
            }
            if video_frame.prior_frames_dropped {
                self.drop_logged = self.drop_logged.saturating_add(1);
            }
            let nalus = annexb_nalu_types(video_frame.codec, &video_frame.payload);
            eprintln!(
                "[wechat-call-video] conf rx frame #{} member={member} fidx={} ts={} codec={:?} stream={} kf={} cfg={} fec={} drop={} orient={} bytes={} nalus={nalus:?}",
                self.frames_ok,
                video_frame.frame_index,
                video_frame.timestamp_ms,
                video_frame.codec,
                video_frame.stream_id,
                video_frame.is_keyframe,
                video_frame.has_codec_config,
                video_frame.fec_recovered,
                video_frame.prior_frames_dropped,
                video_frame.orientation,
                video_frame.payload.len()
            );
        }
    }
}

impl<H: ConferenceMediaHost> ConferenceLoop<'_, H> {
    pub(super) fn run(&mut self, relay_epoch: RelayEpoch) -> Result<()> {
        let relay_qos = Live96::new_relay_qos(
            *self.selected.media_key,
            self.selected.room_key,
            self.selected.room_id,
            self.selected.own_member,
            self.selected.connection_id,
            self.epoch,
        )?;
        let (socket, early_packets) = connect_relay_with_early(
            self.selected,
            relay_epoch,
            self.started,
            || self.host.current() && !self.stop.load(Ordering::Acquire),
            |socket, endpoint, packet| {
                ensure!(
                    self.host.submit(socket, endpoint, packet, &[])?,
                    "Call relay handoff stopped"
                );
                Ok(())
            },
        )?;
        self.report.relay_ready = true;
        self.stage = "receive_failed";
        let ready_at = Instant::now();
        let video_tx = VideoTxPacer::new(self.selected.own_member, 1);
        let observation_deadline = if self.audio.is_some() || self.options.multi_speaker {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(30))
        };
        if !self.options.multi_speaker {
            self.report.observation_started_at_ms = Some(self.started.elapsed().as_millis() as u64);
        }
        let mut link = ConferenceRelay {
            relay_qos,
            socket,
            early_packets,
            application_connected: false,
            ready_at,
            video_tx,
            observation_deadline,
            last_revision: None,
            cached_members: Vec::new(),
            buffer: [0u8; 8198],
        };
        while self.host.current() && !self.stop.load(Ordering::Acquire) {
            self.follow_roster(&mut link)?;
            let active = self.receivers.values().filter(|bound| bound.active).count();
            // A creator may have a relay while every invitee is still
            // ringing. Media ownership becomes ready only with a joined
            // remote source, so application PCM cannot fill an idle uplink.
            if active > 0 && !link.application_connected && self.audio.is_some() {
                self.host.connected()?;
                link.application_connected = true;
            }
            self.report.peak_joined_remote_members =
                self.report.peak_joined_remote_members.max(active);
            if self.observation_finished(&mut link, active)? {
                break;
            }
            if let Some(tone) = self.sender.as_mut() {
                self.stage = "transmit_failed";
                let microphone_enabled = link
                    .cached_members
                    .iter()
                    .find(|member| member.member_id == self.selected.own_member)
                    .is_none_or(|member| member.microphone_enabled != Some(false));
                if let Some(packet) = tone.poll(link.ready_at.elapsed(), microphone_enabled)? {
                    if self
                        .host
                        .submit(&link.socket, self.selected.endpoint, &packet, &[])?
                    {
                        tone.report.submitted_datagrams += 1;
                    }
                }
                self.stage = "receive_failed";
            }
            if let Some(audio) = self.audio {
                self.send_application_media(&mut link, audio)?;
            }
            self.stage = "receive_failed";
            let idle = self.receive_datagrams(&mut link)?;
            if idle {
                let sleep_ms = if link.video_tx.has_pending_packets() {
                    2
                } else {
                    5
                };
                thread::sleep(Duration::from_millis(sleep_ms));
            }
        }
        link.relay_qos.close();
        Ok(())
    }

    fn follow_roster(&mut self, link: &mut ConferenceRelay) -> Result<()> {
        // Hold the roster lock only long enough to detect a new revision and
        // clone the member list. Never hold it across media encode/decode or
        // UDP recv loops, or continuous inbound traffic starves publish_roster.
        let roster_changed = {
            let snapshot = self
                .roster
                .lock()
                .map_err(|_| anyhow::anyhow!("Conference roster unavailable"))?;
            if link.last_revision != Some(snapshot.revision) {
                link.cached_members = snapshot.members.clone();
                link.last_revision = Some(snapshot.revision);
                true
            } else {
                false
            }
        };
        if roster_changed {
            reconcile_roster(
                self.selected,
                self.epoch,
                &link.cached_members,
                &mut self.receivers,
                &mut self.unattributed,
            )?;
            let anchor_ms = self.started.elapsed().as_millis() as u64;
            for bound in self.receivers.values_mut() {
                if bound.active {
                    bound.receiver.anchor_video_clock(anchor_ms);
                }
            }
            self.report.roster_updates += 1;
            if self.audio.is_some() {
                let tracks = self
                    .receivers
                    .iter()
                    .filter(|(_, bound)| {
                        bound.active && !bound.receiver.report.identity_quarantined
                    })
                    .map(|(id, bound)| ConferenceReceiveTrack {
                        member: *id,
                        generation: bound.generation,
                    })
                    .collect();
                self.host.receive_tracks(tracks)?;
            }
        }
        Ok(())
    }

    /// Whether the members left or a generated-tone observation has run its
    /// course; also starts the tone sender once a joined member can be named.
    fn observation_finished(&mut self, link: &mut ConferenceRelay, active: usize) -> Result<bool> {
        let joined_remote = link
            .cached_members
            .iter()
            .any(|member| member.status == 1 && member.member_id != self.selected.own_member);
        let pending_remote = link.cached_members.iter().any(|member| {
            matches!(member.status, 2 | 3) && member.member_id != self.selected.own_member
        });
        if joined_remote {
            self.seen_remote = true;
        } else if self.seen_remote && !pending_remote {
            self.report.all_remotes_left = true;
            return Ok(true);
        }
        if self.sender.is_none() && self.audio.is_none() {
            if let (Some(grouping), Some(reference)) = (
                self.options.transmit_grouping,
                self.receivers
                    .iter()
                    .find(|(_, bound)| bound.active)
                    .map(|(id, _)| *id),
            ) {
                let mut tone = tone::Tone::new(self.selected, reference, self.epoch, grouping)?;
                tone.set_allow_legacy_wrap(self.host.allow_legacy_wrap());
                self.sender = Some(tone);
            }
        }
        if active >= 2 && self.audio.is_none() {
            self.report.two_remote_members_observed = true;
            if link.observation_deadline.is_none() {
                link.observation_deadline = Some(Instant::now() + Duration::from_secs(45));
                self.report.observation_started_at_ms =
                    Some(self.started.elapsed().as_millis() as u64);
            }
        }
        if link
            .observation_deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Ok(true);
        }
        if self.audio.is_none()
            && link.observation_deadline.is_none()
            && link.ready_at.elapsed() >= Duration::from_secs(45)
        {
            self.report.second_speaker_wait_expired = true;
            return Ok(true);
        }
        Ok(false)
    }

    fn send_application_media(
        &mut self,
        link: &mut ConferenceRelay,
        audio: &std::sync::mpsc::Receiver<H::Frame>,
    ) -> Result<()> {
        if self.app_sender.is_none() {
            if let Some(reference) = self
                .receivers
                .iter()
                .find(|(_, bound)| bound.active)
                .map(|(id, _)| *id)
            {
                let mut conf_sender = ConferenceSender::new(
                    self.selected,
                    reference,
                    self.epoch,
                    self.options
                        .transmit_grouping
                        .context("Conference grouping missing")?,
                    link.ready_at.elapsed(),
                )?;
                conf_sender.set_prefer_live98_tx(self.host.prefer_live98_tx());
                conf_sender.set_allow_legacy_wrap(self.host.allow_legacy_wrap());
                self.app_sender = Some(conf_sender);
            }
        }
        if self.app_sender.is_none() {
            return Ok(());
        }
        self.stage = "transmit_failed";
        self.send_application_audio(link, audio)?;
        let any_rx_video = self
            .receivers
            .values()
            .any(|b| b.active && b.receiver.last_video_stream_id().is_some());
        if self.video_enabled || any_rx_video {
            let video_now = Instant::now();
            let now_ms = self.started.elapsed().as_millis() as u64;
            while let Some(member_id) = self.host.take_local_keyframe_request() {
                if let Some(bound) = self.receivers.get_mut(&member_id) {
                    bound.receiver.queue_local_keyframe_request(3);
                }
            }
            self.request_member_video(link, now_ms);
            if self.video_enabled {
                self.send_video_report(link, video_now, now_ms);
            }
        }
        if let Some(video_rx_ch) = self.video {
            self.send_video(link, video_rx_ch)?;
        }
        Ok(())
    }

    fn send_application_audio(
        &mut self,
        link: &ConferenceRelay,
        audio: &std::sync::mpsc::Receiver<H::Frame>,
    ) -> Result<()> {
        let Some(sender) = self.app_sender.as_mut() else {
            return Ok(());
        };
        let generation = self.host.generation();
        if generation != self.output_generation {
            self.source_permits.clear();
            self.tx_audio_buf.clear();
            self.output_generation = generation;
        }
        let now = Instant::now();
        self.tx_audio_buf.drain_from(
            audio,
            now,
            |item| self.host.frame_current(item),
            || self.host.record(MediaMetric::StaleFrames, 1),
        );
        let microphone = link
            .cached_members
            .iter()
            .find(|member| member.member_id == self.selected.own_member)
            .is_none_or(|member| member.microphone_enabled != Some(false));
        let packet = sender.poll(link.ready_at.elapsed(), generation, microphone, || {
            self.tx_audio_buf
                .pop(
                    now,
                    |item| self.host.frame_current(item),
                    || self.host.record(MediaMetric::StaleFrames, 1),
                )
                .map(|item| {
                    let samples = item.samples().to_vec();
                    self.source_permits.push(item);
                    samples
                })
        })?;
        if let Some(packet) = packet {
            let permits = self.source_permits.iter().collect::<Vec<_>>();
            let submitted = self.host.submit_generation(
                &link.socket,
                self.selected.endpoint,
                &packet.packet,
                &permits,
                packet.generation,
            )?;
            self.report.transmit.submitted_datagrams += u64::from(submitted);
            self.source_permits.clear();
        }
        Ok(())
    }

    fn request_member_video(&mut self, link: &ConferenceRelay, now_ms: u64) {
        let Some(sender) = self.app_sender.as_mut() else {
            return;
        };
        for (&member_id, bound) in &mut self.receivers {
            bound
                .receiver
                .set_watching_video(self.host.watches_video(member_id));
            if !bound.active {
                continue;
            }
            if let Some((arq_seq, ranges)) = bound.receiver.poll_due_nack(now_ms) {
                let stream_id = bound.receiver.last_video_stream_id().unwrap_or(1);
                let nack =
                    encode_video_nack(self.selected.own_member, member_id, stream_id, &ranges);
                if let Ok(datagram) =
                    sender.seal_video_nack(link.ready_at.elapsed(), stream_id, &nack)
                {
                    let _ = self
                        .host
                        .submit(&link.socket, self.selected.endpoint, &datagram, &[]);
                    if self.video_trace && self.trace.nack_tx_logged < 64 {
                        self.trace.nack_tx_logged += 1;
                        eprintln!(
                            "[wechat-call-video] conf tx nack #{} seq={arq_seq} stream={stream_id} target={member_id} ranges={ranges:?}",
                            self.trace.nack_tx_logged
                        );
                    }
                }
            }
            for req in
                bound
                    .receiver
                    .poll_due_irequests(self.selected.own_member, member_id, now_ms)
            {
                let Ok(datagram) =
                    sender.seal_video_rtcp(link.ready_at.elapsed(), req.stream_id, &req.payload)
                else {
                    break;
                };
                let _ = self
                    .host
                    .submit(&link.socket, self.selected.endpoint, &datagram, &[]);
                if self.video_trace && !req.is_stream0_fallback {
                    let reason = match req.reason {
                        KeyframeRequestReason::FrameDrop => "drop",
                        KeyframeRequestReason::LocalRequest => "local",
                        KeyframeRequestReason::InitialSync => "initial",
                    };
                    eprintln!(
                        "[wechat-call-video] conf tx ireq reason={reason} stream={} target={member_id} lost_seq={} force={}",
                        req.stream_id, req.lost_point_seq, req.force
                    );
                }
            }
        }
    }

    fn send_video_report(&mut self, link: &ConferenceRelay, video_now: Instant, now_ms: u64) {
        let Some(sender) = self.app_sender.as_mut() else {
            return;
        };
        let awaiting_sync = self.receivers.values().any(|b| {
            b.active
                && b.receiver.is_watching_video()
                && b.receiver.has_active_video_window()
                && !b.receiver.is_video_keyframe_synced()
        });
        let p2s_interval = if awaiting_sync {
            Duration::from_millis(550)
        } else {
            Duration::from_secs(1)
        };
        let due = self.last_p2s_tx.is_none_or(|t| t.elapsed() >= p2s_interval);
        if !due {
            return;
        }
        // Snapshot every active bound receiver so paused/camera-off streams
        // clear stale gap anchors and multi-sender streams roll their 1s
        // windows evenly without starving higher member IDs.
        self.unsent_freezes.next_interval();
        let mut active_reports = Vec::new();
        for (&mid, b) in &mut self.receivers {
            if !b.active {
                continue;
            }
            let was_active = b.receiver.has_active_video_window();
            let synced = b.receiver.is_video_keyframe_synced();
            let mut rep = b.receiver.snapshot_video_p2s(
                mid,
                u32::from(self.selected.connection_id),
                P2S_CODEC_SUPPORT_H264_H265,
                now_ms,
            );
            if was_active && b.receiver.is_watching_video() {
                self.unsent_freezes.add_to(&mut rep, b.generation);
                active_reports.push((synced, rep));
            }
        }
        let unsynced_reports: Vec<&VideoP2sReport> = active_reports
            .iter()
            .filter(|(synced, _)| !*synced)
            .map(|(_, rep)| rep)
            .collect();
        let selected_rep = if !unsynced_reports.is_empty() {
            Some(unsynced_reports[usize::from(self.p2s_seq) % unsynced_reports.len()])
        } else if !active_reports.is_empty() {
            Some(&active_reports[usize::from(self.p2s_seq) % active_reports.len()].1)
        } else {
            None
        };
        // Report only a member whose video arrived in this interval: a
        // report without one would name no real sender and offer codecs
        // that sender may not encode.
        let encoded = match selected_rep {
            Some(p2s_rep) => encode_p2s_report(self.p2s_seq, 2, self.selected.own_member, p2s_rep),
            None => {
                self.last_p2s_tx = Some(video_now);
                Err(anyhow::anyhow!("no member video in this interval"))
            }
        };
        if let Ok(p2s) = encoded {
            self.p2s_seq = self.p2s_seq.wrapping_add(1);
            if let Ok(datagram) = sender.seal_qos_p2s(link.ready_at.elapsed(), &p2s) {
                let _ = self
                    .host
                    .submit(&link.socket, self.selected.endpoint, &datagram, &[]);
                self.last_p2s_tx = Some(video_now);
                if let Some(sent) = selected_rep {
                    self.unsent_freezes.clear(sent.remote_member_id);
                }
            }
        }
    }

    fn send_video(
        &mut self,
        link: &mut ConferenceRelay,
        video_rx_ch: &std::sync::mpsc::Receiver<DirectVideoTx>,
    ) -> Result<()> {
        let Some(sender) = self.app_sender.as_mut() else {
            return Ok(());
        };
        let now_ms = self.started.elapsed().as_millis() as u64;
        let host = self.host;
        let endpoint = self.selected.endpoint;
        let ready_at = link.ready_at;
        let socket = &link.socket;
        let refresh = link.video_tx.drain_and_pace(
            video_rx_ch,
            host.video_generation(),
            now_ms,
            4,
            |_| {},
            |pkt_gen, pkt, retry| {
                if !host.current() || host.video_generation() != pkt_gen {
                    return Ok(VideoTxSendAction::StaleGeneration);
                }
                VideoTxSendAction::submit(
                    retry,
                    || sender.seal_video(ready_at.elapsed(), 1, true, pkt),
                    |datagram| host.submit(socket, endpoint, datagram, &[]),
                )
            },
        )?;
        if refresh {
            host.on_peer_keyframe_requested();
        }
        Ok(())
    }

    /// Receive up to 64 ready datagrams; `true` when none was waiting.
    fn receive_datagrams(&mut self, link: &mut ConferenceRelay) -> Result<bool> {
        let mut idle = false;
        let mut drained = 0usize;
        while drained < 64 {
            let recv_outcome = if let Some(early) = link.early_packets.pop_front() {
                let n = early.len().min(link.buffer.len());
                link.buffer[..n].copy_from_slice(&early[..n]);
                Ok((n, self.selected.endpoint))
            } else {
                link.socket.recv_from(&mut link.buffer)
            };
            match recv_outcome {
                Ok((n, source)) if source == self.selected.endpoint && n <= 8197 => {
                    drained += 1;
                    self.report.datagrams += 1;
                    self.receive_datagram(link, n)?;
                }
                Ok(_) => {
                    drained += 1;
                    self.report.unselected_source += 1;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if drained == 0 {
                        idle = true;
                    }
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(idle)
    }

    fn receive_datagram(&mut self, link: &mut ConferenceRelay, n: usize) -> Result<()> {
        let member = match audio_packet::unverified_live_member(&link.buffer[..n]) {
            Ok((_, member)) => member,
            Err(_) => {
                if n != 0 {
                    *self
                        .report
                        .unsupported_envelopes
                        .entry(link.buffer[0])
                        .or_default() += 1;
                }
                return Ok(());
            }
        };
        if member == 0xffff {
            self.receive_relay_qos(link, n);
            return Ok(());
        }
        let elapsed = self.started.elapsed().as_millis() as u64;
        if self.receivers.contains_key(&member) {
            self.receive_member_media(link, n, member, elapsed)
        } else {
            self.report.unselected_member += 1;
            if !self.unattributed.contains_key(&member) && self.unattributed.len() < 8 {
                self.unattributed
                    .insert(member, Receiver::new(self.selected, member, self.epoch)?);
            }
            if let Some(receiver) = self.unattributed.get_mut(&member) {
                receiver.consume(self.epoch, &link.buffer[..n], elapsed, false)?;
            }
            Ok(())
        }
    }

    fn receive_relay_qos(&mut self, link: &mut ConferenceRelay, n: usize) {
        let Ok(Some(opened)) = link.relay_qos.open(self.epoch, &link.buffer[..n]) else {
            return;
        };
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
                        "[wechat-call-video] conf rx s2p alg={} kbps={} fps={} res={} i_period={} rs={} ireq={} codec={} stream={}",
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

    fn receive_member_media(
        &mut self,
        link: &ConferenceRelay,
        n: usize,
        member: u16,
        elapsed: u64,
    ) -> Result<()> {
        let Some(bound) = self.receivers.get_mut(&member) else {
            return Ok(());
        };
        ensure!(
            self.host.current() && !self.stop.load(Ordering::Acquire),
            "Conference receive admission revoked"
        );
        let consumed = bound.receiver.consume_media(
            self.epoch,
            &link.buffer[..n],
            elapsed,
            bound.active && bound.microphone_enabled != Some(false),
        )?;
        if consumed.nonzero_audio {
            let bin = (elapsed / 1000).min(u64::from(u32::MAX)) as u32;
            record_signal_bin(&mut self.active_signal_bins, &mut self.report, bin, member);
        }
        if consumed.peer_requested_keyframe {
            self.host.on_peer_keyframe_requested();
        }
        // Acknowledgements need the member-keyed sender. Data that arrives
        // before it exists is acknowledged when the member retransmits it.
        if let (Some((stream_id, max_pkt)), Some(sender)) =
            (consumed.rudp_ack, self.app_sender.as_mut())
        {
            if let Ok(feedback) = rudp::encode_rudp_feedback(
                super::super::relay::epoch_ms32(),
                stream_id,
                max_pkt,
                member,
            ) {
                if let Ok(Some(datagram)) = sender.seal_rudp(link.ready_at.elapsed(), &feedback) {
                    // Best effort, like NACK and P2S: a failed send
                    // is retried by the member's retransmission.
                    let sent = matches!(
                        self.host
                            .submit(&link.socket, self.selected.endpoint, &datagram, &[]),
                        Ok(true)
                    );
                    if self.video_trace && sent && self.trace.rudp_acks < 16 {
                        self.trace.rudp_acks += 1;
                        eprintln!(
                            "[wechat-call-rudp] conf tx ack member={member} stream={stream_id} max_pkt={max_pkt}"
                        );
                    }
                }
            }
        }
        if self.audio.is_some() {
            for frame in consumed.audio {
                self.host
                    .receive_track_pcm(member, bound.generation, frame)?;
            }
        }
        let mut ready_frames = Vec::new();
        if let Some(video_frame) = consumed.video {
            ready_frames.push(video_frame);
        }
        while let Some(video_frame) = bound.receiver.pop_ready_video() {
            ready_frames.push(video_frame);
        }
        for video_frame in ready_frames {
            self.trace.frame(self.video_trace, member, &video_frame);
            self.host.receive_video(video_frame)?;
        }
        if self.video_trace
            && self.trace.frames_ok > 0
            && self.trace.last.elapsed() >= Duration::from_secs(2)
        {
            eprintln!(
                "[wechat-call-video] conf rx_summary frames={} fec={} drops={}",
                self.trace.frames_ok, self.trace.total_fec, self.trace.total_drops
            );
            self.trace.last = Instant::now();
        }
        Ok(())
    }

    pub(super) fn flush_signal_bins(&mut self, flush_before_inclusive: Option<u32>) {
        flush_signal_bins_map(
            &mut self.active_signal_bins,
            &mut self.report,
            flush_before_inclusive,
        );
    }
}

fn record_signal_bin(
    active_signal_bins: &mut BTreeMap<u32, BTreeSet<u16>>,
    report: &mut ConferenceMediaReport,
    bin: u32,
    member: u16,
) {
    active_signal_bins.entry(bin).or_default().insert(member);
    if let Some(cutoff) = bin.checked_sub(4) {
        flush_signal_bins_map(active_signal_bins, report, Some(cutoff));
    }
}

fn flush_signal_bins_map(
    active_signal_bins: &mut BTreeMap<u32, BTreeSet<u16>>,
    report: &mut ConferenceMediaReport,
    flush_before_inclusive: Option<u32>,
) {
    while let Some((&bin, _)) = active_signal_bins.first_key_value() {
        if flush_before_inclusive.is_some_and(|cutoff| bin > cutoff) {
            break;
        }
        if let Some(members) = active_signal_bins.remove(&bin) {
            let count = members.len();
            report.max_sources_in_one_second = report.max_sources_in_one_second.max(count);
            if count >= 2 {
                report.overlapping_signal_second_bins += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_bins_preserve_second_zero_overlap_and_slide_past_u16_max() {
        let mut bins = BTreeMap::new();
        let mut report = ConferenceMediaReport::default();

        // Two members speaking during second 0 must not flush prematurely on member 1.
        record_signal_bin(&mut bins, &mut report, 0, 1);
        assert_eq!(bins.len(), 1);
        assert_eq!(report.max_sources_in_one_second, 0);
        record_signal_bin(&mut bins, &mut report, 0, 2);
        assert_eq!(bins.get(&0).map(BTreeSet::len), Some(2));

        // Second 3 still keeps second 0 open (3 < 4).
        record_signal_bin(&mut bins, &mut report, 3, 1);
        assert!(bins.contains_key(&0));

        // Second 4 flushes second 0 with both overlapping speakers counted.
        record_signal_bin(&mut bins, &mut report, 4, 1);
        assert!(!bins.contains_key(&0));
        assert_eq!(report.max_sources_in_one_second, 2);
        assert_eq!(report.overlapping_signal_second_bins, 1);

        // High timestamps past u16::MAX (over 18 hours) stay bounded and count overlaps.
        record_signal_bin(&mut bins, &mut report, 70_000, 1);
        record_signal_bin(&mut bins, &mut report, 70_000, 2);
        record_signal_bin(&mut bins, &mut report, 70_000, 3);
        assert_eq!(bins.len(), 1);
        flush_signal_bins_map(&mut bins, &mut report, None);
        assert!(bins.is_empty());
        assert_eq!(report.max_sources_in_one_second, 3);
        assert_eq!(report.overlapping_signal_second_bins, 2);
    }
}
