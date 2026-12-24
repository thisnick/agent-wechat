//! Generated-media plumbing only: no external host, device or reference client.
//! The relay uses independently specified synthetic D5 fields. Maintained media
//! helpers and a synthetic envelope do not establish wire interoperability or a
//! production-safe cryptographic lifetime.
use super::*;
use crate::calls::pcm_envelope::{self as frame, MediaFrame, MediaHeader};
use openssl::{
    pkey::{Id, PKey},
    sign::Signer,
    symm::{encrypt, Cipher},
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::TryRecvError;
use wechat_calls::tone::PulseTone;
use wechat_protocol::calls::relay::{decrypt_checkin, encrypt_checkin, frame_outer, unframe_outer};

const FRAMES: usize = 40;
const OWN_MEMBER: u16 = 3;
pub(super) const OWNER_HZ: f64 = 880.0;
const PEER_HZ: f64 = 1320.0;
// This short fixture reserves disjoint counters; it does not model negotiation
// or a remote client's key/counter lifetime. Native TX must stay below this.
const PEER_AUDIO_START: u16 = 8192;
// Disjoint 0x70 keepalive range above native's 1024..33791 probe start.
const PEER_KEEPALIVE_START: u16 = 40_000;
const KEEPALIVE_PROBE_REPLY: [u8; 6] = [8, 1, 18, 2, 8, 2];

#[derive(Clone, Copy, Default)]
pub(super) struct PeerScenario {
    ipv6_socket: bool,
    svr_ip_str_override: Option<&'static str>,
    svr_ip_override: Option<u32>,
    svr_port_override: Option<u16>,
    merge_mode: bool,
    ack_preconnect: bool,
}

struct PeerStats {
    checkins: usize,
    sent_primaries: usize,
    received_primaries: usize,
    other_datagrams: usize,
    overlaps: u64,
    samples: Vec<i16>,
}
#[derive(Default)]
struct PeerDiagnostic {
    stage: AtomicU32,
    failure: Mutex<Option<&'static str>>,
}
pub(super) struct LocalPeer {
    pub(super) start: SyncSender<(AudioFormat, MediaEpoch)>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) exchanged: Arc<Notify>,
    sent_primaries: Arc<AtomicUsize>,
    task: Option<thread::JoinHandle<Result<PeerStats>>>,
    diagnostic: Arc<PeerDiagnostic>,
}
impl LocalPeer {
    pub(super) fn bind(scenario: PeerScenario) -> Result<(UdpSocket, SocketAddr, [u8; 32])> {
        let bind_addr: SocketAddr = if scenario.ipv6_socket {
            SocketAddr::from((Ipv6Addr::LOCALHOST, 0))
        } else {
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
        };
        let socket = UdpSocket::bind(bind_addr)?;
        socket.set_nonblocking(true)?;
        let endpoint = socket.local_addr()?;
        let key = crypto::random::<32>()?;
        Ok((socket, endpoint, key))
    }
    pub(super) fn spawn(
        socket: UdpSocket,
        ready: ReadyMedia,
        scenario: PeerScenario,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let exchanged = Arc::new(Notify::new());
        let sent_primaries = Arc::new(AtomicUsize::new(0));
        let (start, receive_start) = mpsc::sync_channel(1);
        let stopping = stop.clone();
        let peer_exchanged = exchanged.clone();
        let peer_sent = sent_primaries.clone();
        let diagnostic = Arc::new(PeerDiagnostic::default());
        let recording = diagnostic.clone();
        let task = thread::Builder::new()
            .name("generated-call-peer".into())
            .spawn(move || {
                let result = peer(
                    socket,
                    ready,
                    scenario,
                    receive_start,
                    &stopping,
                    &peer_exchanged,
                    &peer_sent,
                    &recording,
                );
                if let Err(error) = &result {
                    *recording.failure.lock().unwrap() = Some(peer_failure(error));
                }
                peer_exchanged.notify_one();
                result
            })?;
        Ok(Self {
            start,
            stop,
            exchanged,
            sent_primaries,
            task: Some(task),
            diagnostic,
        })
    }
    fn finish(&mut self) -> Result<PeerStats> {
        self.task
            .take()
            .context("Synthetic peer already joined")?
            .join()
            .map_err(|_| anyhow::anyhow!("Synthetic peer panicked"))?
    }
    pub(super) fn stop_and_join(&mut self) -> usize {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
        self.sent_primaries.load(Ordering::Acquire)
    }
}
impl Drop for LocalPeer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}
pub(super) struct Harness {
    pub(super) fixture: Fixture,
    pub(super) peer: LocalPeer,
    pub(super) owner_state: Mutex<Option<CallState>>,
}
impl Harness {
    pub(super) fn with_scenario(frames_per_packet: u8, scenario: PeerScenario) -> Result<Self> {
        Self::with_scenario_and_duration(frames_per_packet, scenario, None, None)
    }
    pub(super) fn with_scenario_and_duration(
        frames_per_packet: u8,
        scenario: PeerScenario,
        max_duration: Option<Duration>,
        peer_idle_timeout: Option<Duration>,
    ) -> Result<Self> {
        let (socket, endpoint, key) = LocalPeer::bind(scenario)?;
        let ready = ReadyMedia {
            endpoint,
            key,
            frames_per_packet,
            merge_mode: scenario.merge_mode,
            ack_preconnect: scenario.ack_preconnect,
        };
        // Open SQLite and build the Core fixture before spawning the peer thread
        // so setup I/O under load never races the synthetic peer.
        let fixture = Fixture::with_options(
            Case::Normal,
            Some(ready),
            false,
            max_duration,
            peer_idle_timeout,
        );
        let peer = LocalPeer::spawn(socket, ready, scenario)?;
        Ok(Self {
            fixture,
            peer,
            owner_state: Mutex::new(None),
        })
    }
    pub(super) fn diagnose(&self) {
        let stage = self.peer.diagnostic.stage.load(Ordering::Acquire);
        let failure = *self.peer.diagnostic.failure.lock().unwrap();
        let seen = self.fixture.host.seen();
        let count = |route, command| {
            seen.iter()
                .filter(|entry| **entry == (route, command))
                .count()
        };
        eprintln!("local media failure: peer_stage={stage}, peer_code={}, owner_state={:?}, auth={}, ack={}, join={}, sync={}, exit={}", failure.unwrap_or("none"), *self.owner_state.lock().unwrap(), count(CallHostRoute::AppAuth, None), count(CallHostRoute::RingingAck, None), count(CallHostRoute::Transfer, Some(3361)), count(CallHostRoute::LiveSync, None), count(CallHostRoute::Transfer, Some(3380)));
        if let Some(worker) = self.fixture.backend.inner.active.lock().unwrap().clone() {
            let outcome = match *worker.done.lock().unwrap() {
                None => "running",
                Some(BackendOutcome::Ended) => "ended",
                Some(BackendOutcome::Uncertain) => "uncertain",
                _ => "nonterminal",
            };
            let records = self
                .fixture
                .core
                .store
                .call_action_records("one", worker.identity.call_id());
            let media_error = match self.fixture.core.store.runtime(
                "one",
                &format!("call-media-error:{}", worker.identity.call_id()),
            ) {
                Ok(Some(_)) => "present",
                Ok(None) => "absent",
                Err(_) => "unavailable",
            };
            eprintln!("local media worker: outcome={outcome}, lease_current={}, stop={}, media_stop={}, media_error={}, journal_ok={}, journal_actions={}, received={}, unknown={}, rx_frames={}, tx_datagrams={}", worker.lease.current(), worker.stop.load(Ordering::Acquire), worker.media_stop.load(Ordering::Acquire), media_error, records.is_ok(), records.as_ref().map_or(0, Vec::len), records.as_ref().map_or(0, |rows| rows.iter().filter(|row| row.outcome == "received").count()), records.as_ref().map_or(0, |rows| rows.iter().filter(|row| row.outcome == "needs_review").count()), worker.metrics.rx_delivered_frames.load(Ordering::Relaxed), worker.metrics.tx_submitted_datagrams.load(Ordering::Relaxed));
        }
    }
}
fn peer_failure(error: &anyhow::Error) -> &'static str {
    // Only fixed local categories are exported. Never format a dynamic error,
    // packet, account, key or codec input into failure diagnostics.
    match error.to_string().as_str() {
        "Synthetic relay stopped or timed out" => "receive_deadline",
        "Synthetic checkin public fields" => "public_header",
        "Synthetic checkin context" => "context_header",
        "Synthetic checkin extent" => "cipher_extent",
        "Synthetic checkin room/sequence/member" => "room_sequence_member",
        "Synthetic continuation did not install learned addresses" => "learned_addresses",
        "Synthetic initial checkin already has learned address" => "initial_addresses",
        "Synthetic continuation changed socket" => "continuation_source",
        "Synthetic owner attach deadline" => "owner_attach_deadline",
        "Synthetic owner closed" => "owner_closed",
        "Synthetic media peer deadline" => "media_deadline",
        _ if error.is::<std::io::Error>() => "io",
        _ => "validation_or_codec",
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        if thread::panicking() {
            self.diagnose();
        }
        // Also runs during assertion unwinding. Actor::drop joins its media
        // thread before Worker.done; Fixture::drop waits for that completion.
        if let Some(worker) = self.fixture.backend.inner.active.lock().unwrap().clone() {
            worker.stop.store(true, Ordering::Release);
            worker.media_stop.store(true, Ordering::Release);
        }
        self.peer.stop.store(true, Ordering::Release);
    }
}
fn checkin_key() -> Result<[u8; 16]> {
    let hash = openssl::hash::hash(openssl::hash::MessageDigest::md5(), &ROOM_KEY.to_le_bytes())?;
    Ok(hash.as_ref().try_into()?)
}
fn relay_response(command: u64, body: &[u8]) -> Result<Vec<u8>> {
    let public = p::message(&[p::uint(1, command), p::uint(2, 3), p::uint(3, 0)])?;
    let header = p::message(&[p::bytes(1, &public), p::uint(2, ROOM), p::uint(3, 10)])?;
    let random = vec![5; (8 - (body.len() + 10) % 8) % 8 + 3];
    let encrypted = encrypt_checkin(body, &checkin_key()?, &random)?;
    frame_outer(&p::message(&[
        p::bytes(1, &header),
        p::uint(2, encrypted.len() as u64),
        p::bytes(3, &encrypted),
    ])?)
}
fn receive(socket: &UdpSocket, stop: &AtomicBool) -> Result<(Vec<u8>, SocketAddr)> {
    let mut buffer = [0; 8198];
    loop {
        ensure!(
            !stop.load(Ordering::Acquire),
            "Synthetic relay stopped or timed out"
        );
        match socket.recv_from(&mut buffer) {
            Ok((n, source)) => {
                ensure!(
                    source.ip().is_loopback() && n <= 8197,
                    "Synthetic relay source or extent"
                );
                return Ok((buffer[..n].to_vec(), source));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2))
            }
            Err(error) => return Err(error.into()),
        }
    }
}
fn is_initial_checkin(packet: &[u8]) -> Result<bool> {
    let outer = p::decode(unframe_outer(packet)?)?;
    let cipher = p::data(&outer, 3)?;
    let clear = decrypt_checkin(cipher, &checkin_key()?, 4096)?;
    let body = p::decode(&clear)?;
    Ok(p::data(&body, 14)?.is_empty() && p::scalar(&body, 5)? == 0)
}
fn checkin(
    packet: &[u8],
    continued: bool,
    endpoint: SocketAddr,
    source: SocketAddr,
    scenario: PeerScenario,
) -> Result<()> {
    let outer = p::decode(unframe_outer(packet)?)?;
    let header = p::decode(p::data(&outer, 1)?)?;
    let public = p::decode(p::data(&header, 1)?)?;
    ensure!(
        p::scalar(&public, 1)? == 2 && p::scalar(&public, 2)? == 3 && p::scalar(&public, 3)? == 0,
        "Synthetic checkin public fields"
    );
    ensure!(
        p::scalar(&header, 2)? == ROOM
            && p::scalar(&header, 3)? == 10
            && p::scalar(&header, 4)? == u64::from(OWN_MEMBER)
            && p::data(&header, 5)?.is_empty()
            && p::scalar(&header, 6)? == u64::from(OWN_MEMBER)
            && p::scalar(&header, 9)? == 0
            && p::scalar(&header, 10)? == 1,
        "Synthetic checkin context"
    );
    let cipher = p::data(&outer, 3)?;
    ensure!(
        p::scalar(&outer, 2)? == cipher.len() as u64,
        "Synthetic checkin extent"
    );
    let clear = decrypt_checkin(cipher, &checkin_key()?, 4096)?;
    let body = p::decode(&clear)?;
    ensure!(
        p::scalar(&body, 2)? == ROOM
            && p::scalar(&body, 7)? == 1
            && p::scalar(&body, 8)? == u64::from(OWN_MEMBER)
            && p::scalar(&body, 9)? == u64::from(OWN_MEMBER)
            && p::scalar(&body, 20)? == 1,
        "Synthetic checkin room/sequence/member"
    );
    if continued {
        let expected_client = source.ip().to_string();
        let expected_server = scenario
            .svr_ip_str_override
            .map(str::to_owned)
            .unwrap_or_else(|| endpoint.ip().to_string());
        let expected_server_port = scenario
            .svr_port_override
            .unwrap_or_else(|| endpoint.port());
        let expected_server_ip = match expected_server.parse::<IpAddr>()? {
            IpAddr::V4(v4) => u64::from(u32::from_le_bytes(v4.octets())),
            IpAddr::V6(_) => 0,
        };
        ensure!(
            p::data(&body, 14)? == expected_client.as_bytes()
                && p::data(&body, 15)? == expected_server.as_bytes()
                && p::scalar(&body, 4)? == expected_server_ip
                && p::scalar(&body, 5)? == u64::from(source.port())
                && p::scalar(&body, 6)? == u64::from(expected_server_port),
            "Synthetic continuation did not install learned addresses"
        );
    } else {
        ensure!(
            p::data(&body, 14)?.is_empty() && p::scalar(&body, 5)? == 0,
            "Synthetic initial checkin already has learned address"
        );
    }
    Ok(())
}
fn peer_handshake(
    socket: &UdpSocket,
    media: ReadyMedia,
    scenario: PeerScenario,
    stop: &AtomicBool,
    diagnostic: &PeerDiagnostic,
) -> Result<(SocketAddr, usize, Vec<u8>)> {
    let ReadyMedia {
        endpoint,
        merge_mode,
        ..
    } = media;
    diagnostic.stage.store(1, Ordering::Release);
    let (initial, source) = receive(socket, stop)?;
    diagnostic.stage.store(2, Ordering::Release);
    checkin(&initial, false, endpoint, source, scenario)?;
    let client_text = source.ip().to_string();
    let client_numeric = match source.ip() {
        IpAddr::V4(v4) => u64::from(u32::from_le_bytes(v4.octets())),
        IpAddr::V6(_) => 0,
    };
    let server_text = scenario
        .svr_ip_str_override
        .map(str::to_owned)
        .unwrap_or_else(|| endpoint.ip().to_string());
    let server_numeric = u64::from(scenario.svr_ip_override.unwrap_or(0));
    let server_port = u64::from(
        scenario
            .svr_port_override
            .unwrap_or_else(|| endpoint.port()),
    );
    // S2C CheckinResp scalars1..9, SN6=1, merge14 and learned texts12/13.
    let body = p::message(&[
        p::uint(1, ROOM),
        p::uint(2, client_numeric),
        p::uint(3, server_numeric),
        p::uint(4, u64::from(source.port())),
        p::uint(5, server_port),
        p::uint(6, 1),
        p::uint(7, 0),
        p::uint(8, 0),
        p::uint(9, 0),
        p::bytes(12, client_text.as_bytes()),
        p::bytes(13, server_text.as_bytes()),
        p::uint(14, u64::from(merge_mode)),
    ])?;
    let initial_resp = relay_response(0x1002, &body)?;
    diagnostic.stage.store(3, Ordering::Release);
    socket.send_to(&initial_resp, source)?;
    if merge_mode {
        diagnostic.stage.store(7, Ordering::Release);
        return Ok((source, 1, initial_resp));
    }
    diagnostic.stage.store(4, Ordering::Release);
    loop {
        let (packet, same_source) = receive(socket, stop)?;
        ensure!(
            same_source == source,
            "Synthetic continuation changed socket"
        );
        // Relay check-in retransmits every 200 ms; answer a duplicate initial
        // packet idempotently when CPU load delays processing 0x1002.
        if is_initial_checkin(&packet)? {
            checkin(&packet, false, endpoint, source, scenario)?;
            socket.send_to(&initial_resp, source)?;
            continue;
        }
        diagnostic.stage.store(5, Ordering::Release);
        checkin(&packet, true, endpoint, source, scenario)?;
        // Ready is not an ACK request. No control70/probe is synthesized.
        let ready = p::message(&[
            p::uint(1, 0),
            p::uint(2, ROOM),
            p::uint(3, 0),
            p::uint(5, u64::from(OWN_MEMBER)),
            p::uint(6, 1),
            p::uint(7, 0),
        ])?;
        let ready_resp = relay_response(0x1004, &ready)?;
        diagnostic.stage.store(6, Ordering::Release);
        socket.send_to(&ready_resp, source)?;
        diagnostic.stage.store(7, Ordering::Release);
        return Ok((source, 2, ready_resp));
    }
}

fn wait_for_start(
    socket: &UdpSocket,
    source: SocketAddr,
    key: &[u8; 32],
    last_resp: &[u8],
    start: &Receiver<(AudioFormat, MediaEpoch)>,
    stop: &AtomicBool,
) -> Result<(AudioFormat, MediaEpoch, Vec<Vec<u8>>, u16)> {
    let mut early_rx = Vec::new();
    let mut buffer = [0; 8198];
    let mut keepalive_seq = PEER_KEEPALIVE_START;
    let mut next_keepalive = Instant::now();
    loop {
        ensure!(
            !stop.load(Ordering::Acquire),
            "Synthetic owner attach deadline"
        );
        match start.try_recv() {
            Ok((format, epoch)) => return Ok((format, epoch, early_rx, keepalive_seq)),
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => bail!("Synthetic owner closed"),
        }
        // Renew DirectLoop liveness while the test finishes attach_media so a
        // short peer_idle_timeout cannot expire during setup under CPU load.
        if Instant::now() >= next_keepalive {
            let pkt = peer_keepalive(key, keepalive_seq)?;
            let _ = socket.send_to(&pkt, source);
            keepalive_seq = keepalive_seq.wrapping_add(1);
            next_keepalive = Instant::now() + Duration::from_millis(50);
        }
        match socket.recv_from(&mut buffer) {
            Ok((n, from)) if from == source && n > 0 && n <= 8197 => {
                if buffer[0] == 0xd5 {
                    let _ = socket.send_to(last_resp, source);
                } else {
                    early_rx.push(buffer[..n].to_vec());
                }
            }
            Ok(_) => bail!("Unexpected synthetic UDP source or extent"),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

#[derive(Default)]
struct NativeAudioRx {
    start: Option<u16>,
    packets: usize,
    seen_tone: bool,
    leading_silence: usize,
    trailing_silence: usize,
}

impl NativeAudioRx {
    fn accept(
        &mut self,
        opened: &audio_packet::OpenedPayload,
        frames_per_packet: u8,
        decoder: &mut OpusDecoder,
        result: &mut PeerStats,
    ) -> Result<()> {
        let first = *self.start.get_or_insert(opened.sequence);
        ensure!(
            first > 0
                && usize::from(opened.sequence) == usize::from(first) + self.packets
                && opened.sequence < PEER_AUDIO_START,
            "Synthetic native sender counter range or ordering"
        );
        self.packets += 1;
        let audio = audio_packet::parse_ordinary95(opened.payload())?;
        ensure!(
            audio.primaries.len() == usize::from(frames_per_packet),
            "Synthetic native sender packet grouping mismatch"
        );
        for packet in audio.primaries {
            let pcm = decoder.decode(packet)?;
            if !self.seen_tone {
                let peak = pcm.iter().map(|&s| s.unsigned_abs()).max().unwrap_or(0);
                if peak > 64 {
                    self.seen_tone = true;
                } else {
                    // Keepalive silence emitted while attach_media runs under CPU load
                    // still validates Live96 order above without counting against tone.
                    self.leading_silence += 1;
                    ensure!(
                        self.leading_silence <= 250,
                        "Synthetic native leading silence budget"
                    );
                    continue;
                }
            } else if result.received_primaries >= FRAMES {
                let peak = pcm.iter().map(|&s| s.unsigned_abs()).max().unwrap_or(0);
                if peak <= 64 {
                    self.trailing_silence += 1;
                    ensure!(
                        self.trailing_silence <= 250,
                        "Synthetic native trailing silence budget"
                    );
                    continue;
                }
            }
            result.samples.extend(pcm);
            result.received_primaries += 1;
        }
        ensure!(
            result.received_primaries <= FRAMES + 8,
            "Synthetic native media budget"
        );
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn peer(
    socket: UdpSocket,
    media: ReadyMedia,
    scenario: PeerScenario,
    start: Receiver<(AudioFormat, MediaEpoch)>,
    stop: &AtomicBool,
    exchanged: &Notify,
    sent_primaries: &AtomicUsize,
    diagnostic: &PeerDiagnostic,
) -> Result<PeerStats> {
    let ReadyMedia {
        key,
        frames_per_packet,
        ..
    } = media;
    let default_fmt = CallAudioFormat::default();
    let prebuilt_format = AudioFormat::new(
        default_fmt.sample_rate,
        default_fmt.channels,
        default_fmt.frame_ms,
    )?;
    let mut encoder = OpusEncoder::new(prebuilt_format, 20_000)?;
    let mut decoder = OpusDecoder::new(prebuilt_format)?;
    let mut tone = tone(prebuilt_format, PEER_HZ)?;
    let (source, checkins, last_resp) = peer_handshake(&socket, media, scenario, stop, diagnostic)?;
    let (format, epoch, early_rx, mut keepalive_seq) =
        wait_for_start(&socket, source, &key, &last_resp, &start, stop)?;
    ensure!(
        format == prebuilt_format,
        "Synthetic peer format differed from default"
    );
    diagnostic.stage.store(8, Ordering::Release);
    let mut channel = Live96::new(
        key,
        ROOM_KEY,
        MediaContext {
            room_id: ROOM,
            own_member: PEER_MEMBER,
            peer_member: OWN_MEMBER,
            connection_id: 1,
        },
        epoch,
    )?;
    // Receive only: the fixture emitter below owns the peer's disjoint TX range.
    let mut result = PeerStats {
        checkins,
        sent_primaries: 0,
        received_primaries: 0,
        other_datagrams: 0,
        overlaps: 0,
        samples: vec![],
    };
    let mut next = Instant::now();
    let mut next_keepalive = Instant::now() + Duration::from_millis(50);
    let mut native_audio = NativeAudioRx::default();
    let mut pending_rx = std::collections::VecDeque::from(early_rx);
    let mut buffer = [0; 8198];
    diagnostic.stage.store(9, Ordering::Release);
    while !stop.load(Ordering::Acquire) {
        if result.sent_primaries < FRAMES && Instant::now() >= next {
            let first = encoder.encode(&tone.next_frame()?)?;
            let second = encoder.encode(&tone.next_frame()?)?;
            let last = result.sent_primaries + 1;
            let conf = audio_packet::ordinary95_pair(
                0,
                last as u16,
                (last * format.samples_per_frame()) as u32,
                &first,
                &second,
            )?;
            let sequence = PEER_AUDIO_START + u16::try_from(result.sent_primaries / 2)?;
            let packet = peer_audio(&key, sequence, &conf)?;
            ensure!(
                socket.send_to(&packet, source)? == packet.len(),
                "Synthetic media short write"
            );
            result.sent_primaries += 2;
            sent_primaries.store(result.sent_primaries, Ordering::Release);
            next = Instant::now() + Duration::from_millis(40);
            next_keepalive = Instant::now() + Duration::from_millis(50);
        } else if result.sent_primaries == FRAMES
            && result.received_primaries < FRAMES
            && Instant::now() >= next_keepalive
        {
            // Keep DirectLoop alive while CPU load delays native TX completion;
            // stop keepalives once both sides finish exchanging FRAMES.
            let pkt = peer_keepalive(&key, keepalive_seq)?;
            let _ = socket.send_to(&pkt, source);
            keepalive_seq = keepalive_seq.wrapping_add(1);
            next_keepalive = Instant::now() + Duration::from_millis(50);
        }
        let next_packet = if let Some(early) = pending_rx.pop_front() {
            Some(early)
        } else {
            match socket.recv_from(&mut buffer) {
                Ok((n, from)) if from == source && n <= 8197 => Some(buffer[..n].to_vec()),
                Ok(_) => bail!("Unexpected synthetic UDP source or extent"),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => None,
                Err(error) => return Err(error.into()),
            }
        };
        if let Some(pkt) = next_packet {
            if pkt.first() == Some(&0xd5) {
                let _ = socket.send_to(&last_resp, source);
                continue;
            }
            let opened = channel.open(epoch, &pkt)?.context("Synthetic replay")?;
            if opened.packed_kind == 0x10 {
                native_audio.accept(&opened, frames_per_packet, &mut decoder, &mut result)?;
            } else {
                result.other_datagrams += 1;
                ensure!(
                    result.other_datagrams <= 4,
                    "Synthetic protocol traffic budget"
                );
            }
        }
        if result.sent_primaries == FRAMES && result.received_primaries >= FRAMES {
            exchanged.notify_one();
            if frames_per_packet == 2 {
                // Keep sending malformed traffic until the test confirms
                // DirectLoop still timed out the silent peer.
                while !stop.load(Ordering::Acquire) {
                    let _ = socket.send_to(&[0x96, 0x10], source);
                    thread::sleep(Duration::from_millis(20));
                }
            }
            result.overlaps = channel.known_audio_overlaps();
            channel.close();
            diagnostic.stage.store(10, Ordering::Release);
            return Ok(result);
        }
        thread::sleep(Duration::from_millis(2));
    }
    bail!("Synthetic media peer deadline")
}
fn peer_packet(
    key: &[u8; 32],
    packed_kind: u8,
    sequence: u16,
    ts_offset: u16,
    payload: &[u8],
) -> Result<Vec<u8>> {
    // Fixture-only Live96 envelope: nonce = base + (kind << 32) + counter,
    // original 64-bit-nonce ChaCha20, protected little-endian member then payload.
    // The original Poly1305 transcript is zero AAD length, ciphertext, LE length;
    // clear headers are not AAD. See audio_packet's independent primitive vectors.
    let nonce = ROOM_KEY
        .wrapping_add(u64::from(packed_kind) << 32)
        .wrapping_add(u64::from(sequence));
    let mut iv = [0; 16];
    iv[8..].copy_from_slice(&nonce.to_le_bytes());
    let one_time_key = encrypt(Cipher::chacha20(), key, Some(&iv), &[0; 32])?;
    iv[..8].copy_from_slice(&1u64.to_le_bytes());
    let mut clear = PEER_MEMBER.to_le_bytes().to_vec();
    clear.extend(payload);
    let cipher = encrypt(Cipher::chacha20(), key, Some(&iv), &clear)?;
    let signing_key = PKey::private_key_from_raw_bytes(&one_time_key, Id::POLY1305)?;
    let mut signer = Signer::new_without_digest(&signing_key)?;
    signer.update(&0u64.to_le_bytes())?;
    signer.update(&cipher)?;
    signer.update(&(cipher.len() as u64).to_le_bytes())?;
    let tag = signer.sign_to_vec()?;
    ensure!(tag.len() == 16, "Synthetic media tag size");
    let mut packet = vec![0x96, 19];
    packet.extend(ROOM.to_le_bytes());
    packet.extend(PEER_MEMBER.to_le_bytes());
    packet.extend(ts_offset.to_le_bytes());
    packet.push(packed_kind);
    packet.extend(sequence.to_le_bytes());
    packet.extend([0, 1]);
    packet.extend(cipher);
    packet.extend(tag);
    Ok(packet)
}
fn peer_audio(key: &[u8; 32], sequence: u16, payload: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        (PEER_AUDIO_START..PEER_AUDIO_START + FRAMES as u16 / 2).contains(&sequence),
        "Synthetic peer counter range"
    );
    peer_packet(key, 0x10, sequence, sequence - PEER_AUDIO_START, payload)
}
fn peer_keepalive(key: &[u8; 32], sequence: u16) -> Result<Vec<u8>> {
    peer_packet(
        key,
        0x70,
        sequence,
        sequence.wrapping_sub(PEER_KEEPALIVE_START),
        &KEEPALIVE_PROBE_REPLY,
    )
}
pub(super) fn tone(format: AudioFormat, hz: f64) -> Result<PulseTone> {
    Ok(PulseTone::new(
        format,
        hz,
        0.2,
        Duration::from_millis(100),
        Duration::from_millis(100),
    )?)
}
fn check_tone(samples: &[i16], format: AudioFormat, expected: f64, other: f64) {
    assert!(samples.len() >= FRAMES * format.samples_per_frame());
    // Frequency energy is insensitive to Opus lookahead/phase. Exclude the first
    //100ms rather than pretending a lossy codec reproduces exact source bytes.
    let samples = &samples[format.sample_rate() as usize / 10..];
    let power = |hz: f64| {
        let (mut real, mut imaginary) = (0.0, 0.0);
        for (i, sample) in samples.iter().enumerate() {
            let phase = std::f64::consts::TAU * hz * i as f64 / f64::from(format.sample_rate());
            real += f64::from(*sample) * phase.cos();
            imaginary += f64::from(*sample) * phase.sin();
        }
        real * real + imaginary * imaginary
    };
    assert!(power(expected) > 10.0 * power(other).max(1.0));
    let energies = samples
        .chunks_exact(format.samples_per_frame())
        .map(|frame| {
            frame
                .iter()
                .map(|sample| f64::from(*sample).powi(2))
                .sum::<f64>()
                / frame.len() as f64
        })
        .collect::<Vec<_>>();
    let maximum = energies.iter().copied().fold(0.0, f64::max);
    let loud = energies
        .iter()
        .filter(|&&energy| energy > maximum / 10.0)
        .count();
    let quiet = energies
        .iter()
        .filter(|&&energy| energy < maximum / 20.0)
        .count();
    assert!(
        maximum > 100_000.0 && loud >= 8 && quiet >= 8,
        "Generated tone needs sustained pulses and quiet gaps"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generated_audio_crosses_native_queues_opus_encryption_and_local_udp() -> Result<()> {
    for frames_per_packet in [1, 2] {
        run_loopback_scenario(frames_per_packet, PeerScenario::default()).await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generated_audio_reuses_ringing_preconnected_relay_without_duplicate_checkins() -> Result<()>
{
    run_loopback_scenario(
        1,
        PeerScenario {
            ack_preconnect: true,
            ..PeerScenario::default()
        },
    )
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generated_audio_succeeds_with_ipv6_svr_ip_str_and_native_ipv6_relay() -> Result<()> {
    // Reproduces issue #662: IPv4 relay returns an IPv6 svrIpStr and svrPort = 0 in 0x1002.
    run_loopback_scenario(
        1,
        PeerScenario {
            ipv6_socket: false,
            svr_ip_str_override: Some("2001:db8:10:2212:2e::"),
            svr_ip_override: Some(u32::from_le_bytes([198, 51, 100, 9])),
            svr_port_override: Some(0),
            merge_mode: false,
            ack_preconnect: false,
        },
    )
    .await?;

    // End-to-end native IPv6 UDP relay + 1-RTT merged check-in when kernel supports ::1.
    if UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)).is_ok() {
        run_loopback_scenario(
            1,
            PeerScenario {
                ipv6_socket: true,
                svr_ip_str_override: None,
                svr_ip_override: None,
                svr_port_override: None,
                merge_mode: true,
                ack_preconnect: false,
            },
        )
        .await?;
    }
    Ok(())
}

async fn run_loopback_scenario(frames_per_packet: u8, scenario: PeerScenario) -> Result<()> {
    run_with_end(frames_per_packet, scenario, None).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peer_hangup_and_cancel_after_media_have_different_outcomes() -> Result<()> {
    run_with_end(1, PeerScenario::default(), Some(4)).await?;
    run_with_end(1, PeerScenario::default(), Some(5)).await
}

#[expect(clippy::too_many_lines)]
async fn run_with_end(
    frames_per_packet: u8,
    scenario: PeerScenario,
    peer_end: Option<u32>,
) -> Result<()> {
    let mut h = Harness::with_scenario(frames_per_packet, scenario)?;
    let expected_checkins = if scenario.merge_mode { 1 } else { 2 };
    let test = async {
        let f = &h.fixture;
        let service = f.core.call_service("one").unwrap();
        let mut client = service.connect("one", "fixture", true).await?;
        let Some(CallEvent::Hello { audio_format, .. }) = client.events.recv().await else {
            bail!("Synthetic missing Hello")
        };
        ensure!(
            audio_format == CallAudioFormat::default(),
            "Synthetic selected codec format differs from announced format"
        );
        let format = AudioFormat::new(
            audio_format.sample_rate,
            audio_format.channels,
            audio_format.frame_ms,
        )?;
        service
            .command(
                &client.client_id,
                CallCommand::Ready {
                    request_id: "ready".into(),
                    ready: true,
                    format: audio_format,
                    video: None,
                    scope: Some(CallReadyScope::All),
                },
            )
            .await?;
        assert_eq!(
            result(&mut client, "ready").await,
            CallCommandStatus::Accepted
        );
        f.stage(false, 0);
        let offer = f.offer().await;
        service
            .command(
                &client.client_id,
                CallCommand::Answer {
                    request_id: "answer".into(),
                    call_id: offer.call_id.clone(),
                    expected_revision: offer.revision,
                    camera_enabled: None,
                    muted: None,
                },
            )
            .await?;
        // GET/current is observer-safe and intentionally omits this private
        // owner view. Preserve owner events even if Connected precedes the
        // Answer result instead of querying the observer snapshot for it.
        let (token, call) = tokio::time::timeout(Duration::from_secs(30), async {
            let (mut token, mut connected) = (None, None);
            loop {
                match client
                    .events
                    .recv()
                    .await
                    .context("Synthetic owner control closed")?
                {
                    CallEvent::CommandResult {
                        request_id,
                        status,
                        owner_token,
                        ..
                    } if request_id == "answer" => {
                        ensure!(
                            status == CallCommandStatus::Accepted,
                            "Synthetic Answer rejected"
                        );
                        token = Some(owner_token.context("Synthetic missing owner token")?);
                    }
                    CallEvent::State { call } if call.call_id == offer.call_id => {
                        *h.owner_state.lock().unwrap() = Some(call.state);
                        if call.state == CallState::Connected {
                            connected = Some(call);
                        } else if matches!(call.state, CallState::Ended | CallState::Uncertain) {
                            bail!("Synthetic call ended before connecting: {:?}", call.state);
                        }
                    }
                    _ => {}
                }
                if let (Some(token), Some(call)) = (&token, &connected) {
                    return Ok::<_, anyhow::Error>((token.clone(), call.clone()));
                }
            }
        })
        .await
        .context("Synthetic transport did not connect")??;
        let mut media = service
            .attach_media("one", "fixture", &offer.call_id, &client.client_id, &token)
            .await?;
        let CallEvent::MediaReady {
            send_tracks,
            receive_tracks,
            ..
        } = &media.ready
        else {
            bail!("Synthetic missing tracks")
        };
        let Some(CallTrack::Audio {
            id: send_id,
            generation: send_generation,
            direction: send_direction,
            format: send_format,
            ..
        }) = send_tracks.first()
        else {
            bail!("Synthetic missing send audio track")
        };
        let Some(CallTrack::Audio {
            id: receive_id,
            generation: receive_generation,
            direction: receive_direction,
            format: receive_format,
            ..
        }) = receive_tracks.first()
        else {
            bail!("Synthetic missing receive audio track")
        };
        ensure!(
            *send_format == audio_format
                && *receive_format == audio_format
                && *send_direction == CallTrackDirection::Send
                && *receive_direction == CallTrackDirection::Receive,
            "Synthetic announced track format/direction"
        );
        let (send_id, send_generation) = (*send_id, *send_generation);
        let (receive_id, receive_generation) = (*receive_id, *receive_generation);
        let worker = f
            .backend
            .inner
            .active
            .lock()
            .unwrap()
            .clone()
            .context("Synthetic missing worker")?;
        let epoch = MediaEpoch {
            account_generation: nonzero64(worker.lease.authority().generation.as_bytes()),
            logout_epoch: 0,
            call_generation: nonzero64(worker.identity.call_id().as_bytes()),
            key_generation: 1,
        };
        h.peer.start.send((format, epoch))?;
        let media_id = media.id.clone();
        let feed = async {
            let mut tone = tone(format, OWNER_HZ)?;
            for n in 0..FRAMES {
                let raw = frame::encode_pcm(
                    MediaHeader {
                        track_id: send_id,
                        generation: send_generation,
                        sequence: n as u64,
                        timestamp_micros: n as u64 * u64::from(audio_format.frame_ms) * 1000,
                    },
                    format,
                    &tone.next_frame()?,
                )?;
                service.media_frame(&media_id, &raw).await?;
                tokio::time::sleep(Duration::from_millis(u64::from(audio_format.frame_ms))).await;
            }
            Ok::<_, anyhow::Error>(())
        };
        let receive = async {
            let mut samples = vec![];
            for n in 0..FRAMES {
                let raw = media
                    .frames
                    .recv()
                    .await
                    .context("Synthetic owner media closed")?;
                let frame = MediaFrame::decode(&raw, format)?;
                ensure!(
                    frame.header.track_id == receive_id
                        && frame.header.generation == receive_generation
                        && frame.header.sequence == n as u64,
                    "Synthetic owner receive ordering"
                );
                samples.extend(frame.samples());
            }
            Ok::<_, anyhow::Error>(samples)
        };
        let exchanged = h.peer.exchanged.notified();
        let (sent, received) = tokio::join!(feed, receive);
        sent?;
        let received = received?;
        exchanged.await;
        let metrics = &worker.metrics;
        // Delivery publishes PCM before the media worker updates its counter.
        tokio::time::timeout(Duration::from_secs(10), async {
            while metrics.rx_delivered_frames.load(Ordering::Relaxed) < FRAMES as u64 {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .context("Synthetic RX counter publication deadline")?;
        assert_eq!(
            metrics.rx_delivered_frames.load(Ordering::Relaxed),
            FRAMES as u64
        );
        assert!(metrics.tx_submitted_datagrams.load(Ordering::Relaxed) >= (FRAMES / 2) as u64);
        let peer = if frames_per_packet == 2 {
            // Wait for peer_idle_timeout while the peer keeps sending malformed packets.
            f.finished().await;
            h.peer.stop.store(true, Ordering::Release);
            h.peer.finish()?
        } else {
            let peer = h.peer.finish()?;
            if let Some(status) = peer_end {
                f.host.peer_end.store(status, Ordering::Release);
            } else {
                service
                    .command(
                        &client.client_id,
                        CallCommand::Hangup {
                            request_id: "end".into(),
                            call_id: call.call_id,
                            expected_revision: call.revision,
                        },
                    )
                    .await?;
                assert_eq!(
                    result(&mut client, "end").await,
                    CallCommandStatus::Accepted
                );
            }
            f.finished().await;
            peer
        };
        check_tone(&received, format, PEER_HZ, OWNER_HZ);
        check_tone(&peer.samples, format, OWNER_HZ, PEER_HZ);
        assert_eq!(peer.checkins, expected_checkins);
        assert_eq!(peer.sent_primaries, FRAMES);
        assert!((FRAMES..=FRAMES + 8).contains(&peer.received_primaries));
        assert_eq!(peer.overlaps, 0);
        eprintln!("generated local media: owner_samples={}, peer_samples={}, peer_sent_primaries={}, peer_received_native_primaries={}, extra_native_primaries={}, other_datagrams={}, diagnostic_audio_overlaps={}", received.len(), peer.samples.len(), peer.sent_primaries, peer.received_primaries, peer.received_primaries - FRAMES, peer.other_datagrams, peer.overlaps);
        // The two-frame fixture deliberately lets the remote peer time out.
        let success = frames_per_packet == 1 && matches!(peer_end, None | Some(4));
        check_exit(f, &offer.call_id, success)?;
        Ok::<_, anyhow::Error>(())
    };
    let outcome = tokio::time::timeout(Duration::from_secs(45), test).await;
    if !matches!(&outcome, Ok(Ok(()))) {
        h.diagnose();
    }
    outcome.context("Generated native-media test deadline")??;
    Ok(())
}
