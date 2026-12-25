//! Legacy VoIP UDP relay check-in and two-way voice media loop (`LegacyXor` and
//! `0x97`/`0x75` ChaCha20-Poly1305 envelopes, wideband SILK v3 and Opus 16 kHz).

use super::*;
use std::collections::VecDeque;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use wechat_calls::{
    audio::{AudioDecoder, AudioEncoder, AudioFormat},
    opus::{OpusDecoder, OpusEncoder},
    playout::FramePacer,
};
use wechat_protocol::{
    calls::{
        legacy::{legacy_peer_supports_opus, LegacyRelayData},
        legacy_media::{
            pack_legacy_audio, parse_legacy_audio, LegacyAudioCodec, LegacyEnvelopeKind,
            LegacyRelayCipher, LEGACY_DATA_TYPE_AUDIO,
        },
        relay::{
            RelayBusinessType, RelayEpoch, RelayProgress, RelayTarget, RoomInputs, TwoRttRelay,
        },
    },
    silk::{SilkFrameDecoder, SilkFrameEncoder},
};

const RELAY_RETRANSMIT_INTERVAL: Duration = Duration::from_millis(200);
const FIRST_CHECKIN_TIMEOUT: Duration = Duration::from_secs(3);
const TOTAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const LEGACY_SILK_BITRATE: u32 = 24_000;
/// Start sending paced silence frames when no local audio arrives for
/// 100 ms (5 slots). Brief jitter stays silent so live speech is not
/// interleaved with synthetic silence.
const SILENCE_KEEPALIVE_AFTER_SLOTS: u64 = 5;
const SILENCE_PCM_FRAME: [i16; 320] = [0; 320];

fn epoch_ms32() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u32)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_legacy_voice_media(
    worker: &Arc<Worker>,
    sink: &BackendSink,
    runtime: &tokio::runtime::Handle,
    room_id: u32,
    room_key: u64,
    own_member: u16,
    relay: LegacyRelayData,
    audio: Receiver<QueuedAudio>,
    peer_idle_timeout: Duration,
) -> Result<()> {
    let trace = super::legacy_incoming::legacy_trace_enabled();
    let encrypt_strategy = relay.encrypt_strategy.unwrap_or(0);
    // Legacy 1:1 VoIP relay check-in uses business_type = 0.
    let business_type = RelayBusinessType::LegacyVoip;
    let chacha_key: Option<[u8; 32]> = match relay.encrypt_key.as_deref() {
        Some(bytes) if bytes.len() == 32 => Some(bytes.as_slice().try_into()?),
        _ => None,
    };
    let envelope = match encrypt_strategy {
        6 => {
            ensure!(
                chacha_key.is_some(),
                "Missing 32-byte legacy EncryptKey for strategy 6"
            );
            LegacyEnvelopeKind::V97
        }
        5 => {
            ensure!(
                chacha_key.is_some(),
                "Missing 32-byte legacy EncryptKey for strategy 5"
            );
            LegacyEnvelopeKind::V75
        }
        _ => LegacyEnvelopeKind::LegacyXor,
    };
    let tx_codec = if relay
        .cap_info
        .as_deref()
        .is_some_and(legacy_peer_supports_opus)
    {
        LegacyAudioCodec::Opus
    } else {
        LegacyAudioCodec::Silk
    };
    let (socket, endpoint, early) = connect_legacy_relay(
        worker,
        u64::from(room_id),
        room_key,
        own_member,
        business_type,
        &relay.voip_svr_addrs,
        trace,
    )?;
    if trace {
        eprintln!(
            "[wechat-call-legacy] relay ready endpoint={endpoint} enc={encrypt_strategy} env={envelope:?} tx_codec={tx_codec:?} member={own_member} early={}",
            early.len()
        );
    }
    runtime
        .block_on(sink.connected())
        .map_err(|_| anyhow::anyhow!("Call owner unavailable"))?;
    let mut cipher = LegacyRelayCipher::new(
        chacha_key,
        room_key,
        u64::from(room_id),
        u8::try_from(own_member)?,
        0,
        envelope,
    )?;
    cipher.set_allow_sequence_wrap(true);
    let mut loop_state = LegacyVoiceLoop::new(
        worker,
        sink,
        runtime,
        socket,
        endpoint,
        cipher,
        tx_codec,
        audio,
        early,
        peer_idle_timeout,
        trace,
    )?;
    loop_state.run()
}

fn connect_legacy_relay(
    worker: &Arc<Worker>,
    room_id: u64,
    room_key: u64,
    own_member: u16,
    business_type: RelayBusinessType,
    candidates: &[SocketAddr],
    trace: bool,
) -> Result<(UdpSocket, SocketAddr, VecDeque<Vec<u8>>)> {
    ensure!(!candidates.is_empty(), "No legacy relay server addresses");
    let started = Instant::now();
    let mut last_error = anyhow::anyhow!("No legacy relay candidate reached Ready");
    for (idx, &endpoint) in candidates.iter().enumerate() {
        ensure!(
            worker.current() && !worker.stop.load(Ordering::Acquire),
            "Legacy call stopped during relay setup"
        );
        if started.elapsed() >= TOTAL_CONNECT_TIMEOUT {
            break;
        }
        if trace {
            eprintln!(
                "[wechat-call-legacy] trying relay candidate {idx}/{} endpoint={endpoint} biz={}",
                candidates.len(),
                business_type.wire_value()
            );
        }
        match connect_one_candidate(
            worker,
            room_id,
            room_key,
            own_member,
            business_type,
            endpoint,
            (idx + 1) as u64,
            trace,
        ) {
            Ok(ready) => return Ok(ready),
            Err(error) => {
                if trace {
                    eprintln!("[wechat-call-legacy] candidate {endpoint} failed: {error:#}");
                }
                last_error = error;
            }
        }
    }
    Err(last_error)
}

#[allow(clippy::too_many_arguments)]
fn connect_one_candidate(
    worker: &Arc<Worker>,
    room_id: u64,
    room_key: u64,
    own_member: u16,
    business_type: RelayBusinessType,
    endpoint: SocketAddr,
    attempt_id: u64,
    trace: bool,
) -> Result<(UdpSocket, SocketAddr, VecDeque<Vec<u8>>)> {
    let bind_addr: SocketAddr = match endpoint {
        SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
        SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
    };
    let socket = UdpSocket::bind(bind_addr).context("Legacy relay UDP bind failed")?;
    socket
        .set_nonblocking(true)
        .context("Legacy relay socket setup failed")?;
    let target = RelayTarget {
        room_id,
        room_key,
        own_member,
        connection_id: 0,
        endpoint,
        merge_mode: false,
    };
    let room = RoomInputs::initial_for_target(&target, 4, epoch_ms32(), epoch_ms32());
    let epoch = RelayEpoch {
        account_generation: nonzero64(worker.lease.authority().generation.as_bytes()),
        logout_epoch: 0,
        call_generation: nonzero64(worker.identity.call_id().as_bytes()),
        key_generation: 1,
        socket_generation: attempt_id,
        attempt_id,
    };
    let mut checkin = TwoRttRelay::new_with_business_type(
        room,
        room_key,
        endpoint,
        epoch,
        15_000,
        business_type,
    )?;
    let started = Instant::now();
    let clock = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let random = crypto::random::<10>()?;
    let mut active =
        checkin.prepare_initial(epoch, clock(), &random[..checkin.random_bytes_needed()?])?;
    ensure!(
        send_datagram(&socket, endpoint, &active, worker, &[])?,
        "Legacy relay send stopped"
    );
    let mut last_tx = Instant::now();
    let mut got_first_checkin = false;
    let mut dup_logged = 0usize;
    let mut opaque_logged = 0usize;
    let mut buf = [0u8; 8198];
    let mut early = VecDeque::new();
    while !checkin.is_ready() {
        ensure!(
            worker.current() && !worker.stop.load(Ordering::Acquire),
            "Legacy call stopped during relay setup"
        );
        let limit = if got_first_checkin {
            TOTAL_CONNECT_TIMEOUT
        } else {
            FIRST_CHECKIN_TIMEOUT
        };
        ensure!(
            started.elapsed() < limit,
            "Legacy relay candidate timed out"
        );
        if last_tx.elapsed() >= RELAY_RETRANSMIT_INTERVAL {
            let _ = send_datagram(&socket, endpoint, &active, worker, &[])?;
            last_tx = Instant::now();
        }
        match socket.recv_from(&mut buf) {
            Ok((n, source)) if source == endpoint && n > 0 && n <= 8197 && buf[0] == 0xd5 => {
                if handle_checkin_reply(
                    &mut checkin,
                    &socket,
                    endpoint,
                    worker,
                    &buf[..n],
                    source,
                    epoch,
                    clock(),
                    trace,
                    &mut active,
                    &mut last_tx,
                    &mut dup_logged,
                    &mut opaque_logged,
                )? {
                    got_first_checkin = true;
                }
            }
            Ok((n, source)) if source == endpoint && n > 0 && n <= 8197 => {
                if trace && early.len() < 5 {
                    eprintln!(
                        "[wechat-call-legacy] rx early non-0xd5 from {endpoint} magic=0x{:02x} len={n} head={:02x?}",
                        buf[0],
                        &buf[..n.min(32)]
                    );
                }
                if early.len() < 128 {
                    early.push_back(buf[..n].to_vec());
                }
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok((socket, endpoint, early))
}

#[allow(clippy::too_many_arguments)]
fn handle_checkin_reply(
    checkin: &mut TwoRttRelay,
    socket: &UdpSocket,
    endpoint: SocketAddr,
    worker: &Arc<Worker>,
    datagram: &[u8],
    source: SocketAddr,
    epoch: RelayEpoch,
    now_ms: u64,
    trace: bool,
    active: &mut Vec<u8>,
    last_tx: &mut Instant,
    dup_logged: &mut usize,
    opaque_logged: &mut usize,
) -> Result<bool> {
    match checkin.receive(datagram, source, epoch, now_ms) {
        Ok(RelayProgress::FirstCheckin) => {
            if trace {
                let r = checkin.room();
                eprintln!(
                    "[wechat-call-legacy] rx first checkin from {endpoint} client={}:{} server={}:{}",
                    r.client_text, r.client_port, r.server_text, r.server_port
                );
            }
            let header = epoch_ms32();
            let body = epoch_ms32();
            let random = crypto::random::<10>()?;
            let pad = checkin.continuation_random_bytes_needed(header, body)?;
            *active = checkin.prepare_continuation(epoch, now_ms, header, body, &random[..pad])?;
            let _ = send_datagram(socket, endpoint, active, worker, &[])?;
            *last_tx = Instant::now();
            Ok(true)
        }
        Ok(RelayProgress::Ready) => {
            if trace {
                eprintln!("[wechat-call-legacy] rx Ready from {endpoint}");
            }
            Ok(false)
        }
        Ok(RelayProgress::DuplicateCheckin) => {
            if trace && *dup_logged < 3 {
                *dup_logged += 1;
                eprintln!(
                    "[wechat-call-legacy] rx duplicate checkin from {endpoint} len={}",
                    datagram.len()
                );
            }
            Ok(false)
        }
        Ok(RelayProgress::Opaque) => {
            if trace && *opaque_logged < 5 {
                *opaque_logged += 1;
                eprintln!(
                    "[wechat-call-legacy] rx opaque 0xd5 from {endpoint} len={} head={:02x?}",
                    datagram.len(),
                    &datagram[..datagram.len().min(48)]
                );
            }
            Ok(false)
        }
        Err(error) => {
            if trace {
                eprintln!(
                    "[wechat-call-legacy] checkin rx err: {error:#} len={} head={:02x?}",
                    datagram.len(),
                    &datagram[..datagram.len().min(32)]
                );
            }
            Err(error)
        }
    }
}

struct LegacyAudioTx {
    tx_codec: LegacyAudioCodec,
    opus_enc: OpusEncoder,
    silk_enc: SilkFrameEncoder,
    encoder_generation: u32,
    missing_audio_slots: u64,
    silence_active: bool,
    tx_started: bool,
    rtp_seq: u16,
    rtp_ts: u32,
}

impl LegacyAudioTx {
    fn new(format: AudioFormat, tx_codec: LegacyAudioCodec, generation: u32) -> Result<Self> {
        Ok(Self {
            tx_codec,
            opus_enc: OpusEncoder::new(format, 20_000)?,
            silk_enc: SilkFrameEncoder::new(LEGACY_SILK_BITRATE)?,
            encoder_generation: generation,
            missing_audio_slots: 0,
            silence_active: false,
            tx_started: false,
            rtp_seq: 1,
            rtp_ts: 320,
        })
    }

    fn reset_encoder(&mut self) -> Result<()> {
        match self.tx_codec {
            LegacyAudioCodec::Opus => self.opus_enc.reset()?,
            LegacyAudioCodec::Silk => self.silk_enc = SilkFrameEncoder::new(LEGACY_SILK_BITRATE)?,
            other => bail!("Unsupported legacy audio codec {other:?}"),
        }
        Ok(())
    }

    fn sync_generation(&mut self, current_generation: u32) -> Result<()> {
        if current_generation != self.encoder_generation {
            self.reset_encoder()?;
            self.encoder_generation = current_generation;
            self.missing_audio_slots = 0;
            self.silence_active = false;
        }
        Ok(())
    }

    fn poll_slot(
        &mut self,
        cipher: &mut LegacyRelayCipher,
        skipped_now: u64,
        frame: Option<&[i16]>,
        allow_silence: bool,
        mut send: impl FnMut(&[u8]) -> Result<bool>,
    ) -> Result<Option<(usize, usize)>> {
        if skipped_now > 0 {
            if self.tx_started {
                self.rtp_ts = self
                    .rtp_ts
                    .wrapping_add((skipped_now as u32).wrapping_mul(320));
            }
            self.missing_audio_slots = self.missing_audio_slots.saturating_add(skipped_now);
        }
        if let Some(samples) = frame {
            self.missing_audio_slots = 0;
            self.silence_active = false;
            return self.encode_and_send(cipher, samples, &mut send).map(Some);
        }
        self.missing_audio_slots = self.missing_audio_slots.saturating_add(1);
        if self.missing_audio_slots <= SILENCE_KEEPALIVE_AFTER_SLOTS {
            if self.tx_started {
                self.rtp_ts = self.rtp_ts.wrapping_add(320);
            }
            return Ok(None);
        }
        if !allow_silence {
            return Ok(None);
        }
        if !self.silence_active {
            self.reset_encoder()?;
            self.silence_active = true;
        }
        self.encode_and_send(cipher, &SILENCE_PCM_FRAME, &mut send)
            .map(Some)
    }

    fn encode_and_send(
        &mut self,
        cipher: &mut LegacyRelayCipher,
        samples: &[i16],
        send: &mut impl FnMut(&[u8]) -> Result<bool>,
    ) -> Result<(usize, usize)> {
        let encoded = match self.tx_codec {
            LegacyAudioCodec::Opus => self.opus_enc.encode(samples)?,
            LegacyAudioCodec::Silk => self.silk_enc.encode_frame(samples)?,
            other => bail!("Unsupported legacy audio codec {other:?}"),
        };
        let framed = pack_legacy_audio(self.tx_codec, self.rtp_seq, self.rtp_ts, &encoded)?;
        self.tx_started = true;
        self.rtp_seq = self.rtp_seq.wrapping_add(1);
        self.rtp_ts = self.rtp_ts.wrapping_add(320);
        let packet = cipher.seal(LEGACY_DATA_TYPE_AUDIO, &framed)?;
        let lens = (packet.len(), encoded.len());
        if !send(&packet)? {
            self.reset_encoder()?;
        }
        Ok(lens)
    }
}

struct LegacyVoiceLoop<'a> {
    worker: &'a Arc<Worker>,
    sink: &'a BackendSink,
    runtime: &'a tokio::runtime::Handle,
    socket: UdpSocket,
    endpoint: SocketAddr,
    cipher: LegacyRelayCipher,
    tx: LegacyAudioTx,
    audio: Receiver<QueuedAudio>,
    early: VecDeque<Vec<u8>>,
    opus_dec: OpusDecoder,
    silk_dec: SilkFrameDecoder,
    started: Instant,
    pacer: FramePacer,
    peer_idle_timeout: Duration,
    last_peer_activity: Instant,
    trace: bool,
    rx_logged: usize,
    rx_err_logged: usize,
    rx_decode_logged: usize,
    tx_logged: usize,
}

impl<'a> LegacyVoiceLoop<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        worker: &'a Arc<Worker>,
        sink: &'a BackendSink,
        runtime: &'a tokio::runtime::Handle,
        socket: UdpSocket,
        endpoint: SocketAddr,
        cipher: LegacyRelayCipher,
        tx_codec: LegacyAudioCodec,
        audio: Receiver<QueuedAudio>,
        early: VecDeque<Vec<u8>>,
        peer_idle_timeout: Duration,
        trace: bool,
    ) -> Result<Self> {
        let format = AudioFormat::new(16000, 1, 20)?;
        let generation = worker.generation.load(Ordering::Acquire);
        Ok(Self {
            worker,
            sink,
            runtime,
            socket,
            endpoint,
            cipher,
            tx: LegacyAudioTx::new(format, tx_codec, generation)?,
            audio,
            early,
            opus_dec: OpusDecoder::new(format)?,
            silk_dec: SilkFrameDecoder::new()?,
            started: Instant::now(),
            pacer: FramePacer::new(format, Duration::ZERO),
            peer_idle_timeout,
            last_peer_activity: Instant::now(),
            trace,
            rx_logged: 0,
            rx_err_logged: 0,
            rx_decode_logged: 0,
            tx_logged: 0,
        })
    }

    fn run(&mut self) -> Result<()> {
        let mut buf = [0u8; 8198];
        while self.worker.current() && !self.worker.stop.load(Ordering::Acquire) {
            ensure!(
                self.last_peer_activity.elapsed() < self.peer_idle_timeout,
                "Call peer activity timed out"
            );
            self.drain_rx(&mut buf)?;
            if !self.worker.current() || self.worker.stop.load(Ordering::Acquire) {
                break;
            }
            self.send_tx()?;
            thread::sleep(Duration::from_millis(4));
        }
        Ok(())
    }

    fn drain_rx(&mut self, buf: &mut [u8; 8198]) -> Result<()> {
        for _ in 0..64 {
            let outcome = if let Some(pkt) = self.early.pop_front() {
                let n = pkt.len().min(buf.len());
                buf[..n].copy_from_slice(&pkt[..n]);
                Ok((n, self.endpoint))
            } else {
                self.socket.recv_from(buf)
            };
            match outcome {
                Ok((n, source)) if source == self.endpoint && n > 0 && n <= 8197 => {
                    if buf[0] == 0xd5 {
                        continue;
                    }
                    match self.cipher.open(&buf[..n]) {
                        Ok(Some(opened)) => {
                            self.last_peer_activity = Instant::now();
                            let payload = opened.payload();
                            if self.trace && self.rx_logged < 16 {
                                self.rx_logged += 1;
                                eprintln!(
                                    "[wechat-call-legacy] rx pkt magic=0x{:02x} member={} conn={} sn={} dtype=0x{:02x} seq={} len={} bytes={:02x?}",
                                    opened.magic,
                                    opened.member_idx,
                                    opened.conn_id,
                                    opened.sn,
                                    opened.data_type,
                                    opened.seq,
                                    payload.len(),
                                    &payload[..payload.len().min(64)]
                                );
                            }
                            self.handle_rx_payload(payload)?;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            if self.trace && self.rx_err_logged < 16 {
                                self.rx_err_logged += 1;
                                eprintln!(
                                    "[wechat-call-legacy] rx open err: {error:#} len={n} head={:02x?}",
                                    &buf[..n.min(24)]
                                );
                            }
                        }
                    }
                }
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn handle_rx_payload(&mut self, payload: &[u8]) -> Result<()> {
        if payload.first() != Some(&1) {
            return Ok(());
        }
        let parsed = match parse_legacy_audio(payload) {
            Ok(parsed) => parsed,
            Err(error) => {
                if self.trace && self.rx_decode_logged < 10 {
                    self.rx_decode_logged += 1;
                    eprintln!("[wechat-call-legacy] rx audio parse err: {error:#}");
                }
                return Ok(());
            }
        };
        for frame in parsed.frames {
            let decoded: Result<Vec<i16>> = match parsed.codec {
                LegacyAudioCodec::Opus => self.opus_dec.decode(frame).map_err(anyhow::Error::from),
                LegacyAudioCodec::Silk => self.silk_dec.decode_frame(frame),
                other => Err(anyhow::anyhow!("Unsupported legacy audio codec {other:?}")),
            };
            match decoded {
                Ok(samples) => {
                    if self.trace && self.rx_decode_logged < 10 {
                        self.rx_decode_logged += 1;
                        eprintln!(
                            "[wechat-call-legacy] rx decoded codec={:?} frame_len={} samples={}",
                            parsed.codec,
                            frame.len(),
                            samples.len()
                        );
                    }
                    for chunk in samples.chunks_exact(320) {
                        self.worker
                            .metrics
                            .rx_delivered_frames
                            .fetch_add(1, Ordering::Relaxed);
                        admission::deliver_pcm(
                            self.worker,
                            self.sink,
                            self.runtime.block_on(self.sink.audio(chunk)),
                        )?;
                    }
                }
                Err(error) => {
                    if self.trace && self.rx_decode_logged < 10 {
                        self.rx_decode_logged += 1;
                        eprintln!(
                            "[wechat-call-legacy] rx decode err codec={:?} frame_len={}: {error:#}",
                            parsed.codec,
                            frame.len()
                        );
                    }
                }
            }
        }
        Ok(())
    }

    fn send_tx(&mut self) -> Result<()> {
        self.tx
            .sync_generation(self.worker.generation.load(Ordering::Acquire))?;
        let skipped_before = self.pacer.skipped_slots();
        if !self.pacer.poll(self.started.elapsed())? {
            return Ok(());
        }
        let skipped_now = self.pacer.skipped_slots().saturating_sub(skipped_before);
        let mut next_frame = None;
        while let Ok(item) = self.audio.try_recv() {
            if audio_current(self.worker, &item) {
                next_frame = Some(item);
                break;
            }
            self.worker
                .metrics
                .tx_stale_frames
                .fetch_add(1, Ordering::Relaxed);
        }
        if next_frame.is_none() {
            self.worker
                .metrics
                .tx_input_underruns
                .fetch_add(1, Ordering::Relaxed);
        }
        let allow_silence = self.worker.current() && !self.worker.stop.load(Ordering::Acquire);
        let samples = next_frame
            .as_ref()
            .map(|frame| frame.request.samples.as_slice());
        let socket = &self.socket;
        let endpoint = self.endpoint;
        let worker = self.worker;
        let frame_ref = next_frame.as_ref();
        if let Some((pkt_len, enc_len)) = self.tx.poll_slot(
            &mut self.cipher,
            skipped_now,
            samples,
            allow_silence,
            |packet| {
                if let Some(frame) = frame_ref {
                    send_datagram(socket, endpoint, packet, worker, &[frame])
                } else {
                    send_datagram(socket, endpoint, packet, worker, &[])
                }
            },
        )? {
            if self.trace && self.tx_logged < 10 {
                self.tx_logged += 1;
                eprintln!(
                    "[wechat-call-legacy] tx audio codec={:?} pkt_len={pkt_len} enc_len={enc_len}",
                    self.tx.tx_codec
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_loud_frame() -> Vec<i16> {
        (0..320usize)
            .map(|i| {
                if (i / 8).is_multiple_of(2) {
                    10_000
                } else {
                    -10_000
                }
            })
            .collect()
    }

    fn test_ciphers() -> (LegacyRelayCipher, LegacyRelayCipher) {
        let mut tx =
            LegacyRelayCipher::new(None, 77, 42, 1, 0, LegacyEnvelopeKind::LegacyXor).unwrap();
        tx.set_allow_sequence_wrap(true);
        let mut rx =
            LegacyRelayCipher::new(None, 77, 42, 0, 0, LegacyEnvelopeKind::LegacyXor).unwrap();
        rx.set_allow_sequence_wrap(true);
        (tx, rx)
    }

    fn decode_legacy_packets(
        rx: &mut LegacyRelayCipher,
        codec: LegacyAudioCodec,
        packets: &[Vec<u8>],
    ) -> Vec<(u16, u32, u16)> {
        let format = AudioFormat::new(16000, 1, 20).unwrap();
        packets
            .iter()
            .map(|pkt| {
                let opened = rx.open(pkt).unwrap().unwrap();
                let audio = parse_legacy_audio(opened.payload()).unwrap();
                assert_eq!(audio.codec, codec);
                assert_eq!(audio.frames.len(), 1);
                let pcm = match codec {
                    LegacyAudioCodec::Opus => OpusDecoder::new(format)
                        .unwrap()
                        .decode(audio.frames[0])
                        .unwrap(),
                    LegacyAudioCodec::Silk => SilkFrameDecoder::new()
                        .unwrap()
                        .decode_frame(audio.frames[0])
                        .unwrap(),
                    other => panic!("unexpected legacy codec {other:?}"),
                };
                let peak = pcm.iter().map(|&s| s.unsigned_abs()).max().unwrap_or(0);
                (audio.sequence, audio.timestamp, peak)
            })
            .collect()
    }

    #[test]
    fn legacy_tx_preserves_grace_sends_silence_and_keeps_rtp_continuous_for_opus_and_silk() {
        let format = AudioFormat::new(16000, 1, 20).unwrap();
        let loud = test_loud_frame();
        for codec in [LegacyAudioCodec::Opus, LegacyAudioCodec::Silk] {
            let (mut tx_cipher, mut rx_cipher) = test_ciphers();
            let mut tx = LegacyAudioTx::new(format, codec, 1).unwrap();
            let mut sent = Vec::new();

            // 1. Speech frame (seq=1, ts=320).
            tx.poll_slot(&mut tx_cipher, 0, Some(&loud), true, |pkt| {
                sent.push(pkt.to_vec());
                Ok(true)
            })
            .unwrap();
            assert_eq!(sent.len(), 1);

            // 2. Five missing slots (100 ms grace): zero silence packets emitted.
            for _ in 0..SILENCE_KEEPALIVE_AFTER_SLOTS {
                tx.poll_slot(&mut tx_cipher, 0, None, true, |pkt| {
                    sent.push(pkt.to_vec());
                    Ok(true)
                })
                .unwrap();
            }
            assert_eq!(sent.len(), 1);

            // 3. Two silence keepalive slots (seq=2..=3, ts=7*320..=8*320).
            for _ in 0..2 {
                tx.poll_slot(&mut tx_cipher, 0, None, true, |pkt| {
                    sent.push(pkt.to_vec());
                    Ok(true)
                })
                .unwrap();
            }
            assert_eq!(sent.len(), 3);

            // 4. Two skipped pacer slots + resumed speech (seq=4, ts=11*320).
            tx.poll_slot(&mut tx_cipher, 2, Some(&loud), true, |pkt| {
                sent.push(pkt.to_vec());
                Ok(true)
            })
            .unwrap();
            assert_eq!(sent.len(), 4);

            let parsed = decode_legacy_packets(&mut rx_cipher, codec, &sent);
            assert_eq!(
                parsed.iter().map(|(s, t, _)| (*s, *t)).collect::<Vec<_>>(),
                vec![(1, 320), (2, 7 * 320), (3, 8 * 320), (4, 11 * 320)]
            );
            assert!(parsed[0].2 > 500, "{codec:?} speech peak={}", parsed[0].2);
            assert!(
                parsed[1].2 <= 4 && parsed[2].2 <= 4,
                "{codec:?} silence peaks={:?}",
                (&parsed[1].2, &parsed[2].2)
            );
            assert!(parsed[3].2 > 500, "{codec:?} resumed peak={}", parsed[3].2);
        }
    }

    #[test]
    fn legacy_tx_resets_encoder_on_generation_bump_and_rejected_submit_and_stops_on_hangup() {
        let format = AudioFormat::new(16000, 1, 20).unwrap();
        let loud = test_loud_frame();
        for codec in [LegacyAudioCodec::Opus, LegacyAudioCodec::Silk] {
            let (mut tx_cipher, mut rx_cipher) = test_ciphers();
            let mut tx = LegacyAudioTx::new(format, codec, 1).unwrap();
            let mut sent = Vec::new();

            // Loud speech rejected at send gate must reset the encoder so the
            // immediately following zero frame carries no speech lookahead.
            tx.poll_slot(&mut tx_cipher, 0, Some(&loud), true, |_| Ok(false))
                .unwrap();
            tx.poll_slot(&mut tx_cipher, 0, Some(&SILENCE_PCM_FRAME), true, |pkt| {
                sent.push(pkt.to_vec());
                Ok(true)
            })
            .unwrap();
            // Generation bump (mute/clear) after loud speech resets encoder & grace.
            tx.poll_slot(&mut tx_cipher, 0, Some(&loud), true, |pkt| {
                sent.push(pkt.to_vec());
                Ok(true)
            })
            .unwrap();
            tx.sync_generation(2).unwrap();
            for _ in 0..SILENCE_KEEPALIVE_AFTER_SLOTS {
                tx.poll_slot(&mut tx_cipher, 0, None, true, |pkt| {
                    sent.push(pkt.to_vec());
                    Ok(true)
                })
                .unwrap();
            }
            assert_eq!(sent.len(), 2);
            tx.poll_slot(&mut tx_cipher, 0, None, true, |pkt| {
                sent.push(pkt.to_vec());
                Ok(true)
            })
            .unwrap();
            assert_eq!(sent.len(), 3);

            // Hang-up / stop (allow_silence == false) stops silence immediately.
            tx.poll_slot(&mut tx_cipher, 0, None, false, |pkt| {
                sent.push(pkt.to_vec());
                Ok(true)
            })
            .unwrap();
            assert_eq!(sent.len(), 3);

            let parsed = decode_legacy_packets(&mut rx_cipher, codec, &sent);
            assert!(
                parsed[0].2 <= 4,
                "{codec:?} post-reject silence peak={}",
                parsed[0].2
            );
            assert!(parsed[1].2 > 500, "{codec:?} pre-mute peak={}", parsed[1].2);
            assert!(
                parsed[2].2 <= 4,
                "{codec:?} post-mute silence peak={}",
                parsed[2].2
            );
        }
    }
}
