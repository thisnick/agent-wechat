use super::audio_tx::{MAX_PENDING_PAIR_GAP_SLOTS, SILENCE_KEEPALIVE_AFTER_SLOTS};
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
    // Send the leading orientation virtual frame first, then exercise blocked-then-retried
    // submission on Frame 1's media packet so its ARQ cache visibility is checked.
    let mut vf_seen = false;
    pacer
        .drain_and_pace(
            &rx,
            1,
            10,
            1,
            |_| {},
            |_, packet, retry| {
                assert!(parse_rsm_packet_header(packet).unwrap().is_virtual_frame);
                vf_seen = true;
                submit_video(&mut cache, packet, 10, retry, || Ok(vec![41]), |_| Ok(true))
            },
        )
        .unwrap();
    assert!(vf_seen);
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
        let nack =
            parse_video_nack(&encode_video_nack(1, 0, 1, &[(seq, seq.wrapping_add(1))])).unwrap();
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

struct TestFrame {
    generation: u32,
    samples: Vec<i16>,
}
impl TestFrame {
    fn new(samples: Vec<i16>) -> Self {
        Self {
            generation: 1,
            samples,
        }
    }
    fn with_generation(generation: u32, samples: Vec<i16>) -> Self {
        Self {
            generation,
            samples,
        }
    }
}
impl DirectAudioFrame for TestFrame {
    fn generation(&self) -> u32 {
        self.generation
    }
    fn samples(&self) -> &[i16] {
        &self.samples
    }
}

struct RecordingHost {
    current: std::sync::atomic::AtomicBool,
    generation: std::sync::atomic::AtomicU32,
    submit_ok: std::sync::atomic::AtomicBool,
    sent: std::sync::Mutex<Vec<Vec<u8>>>,
}
impl RecordingHost {
    fn new() -> Self {
        Self {
            current: std::sync::atomic::AtomicBool::new(true),
            generation: std::sync::atomic::AtomicU32::new(1),
            submit_ok: std::sync::atomic::AtomicBool::new(true),
            sent: std::sync::Mutex::new(Vec::new()),
        }
    }
}
impl DirectMediaHost for RecordingHost {
    type Frame = TestFrame;
    fn current(&self) -> bool {
        self.current.load(std::sync::atomic::Ordering::Acquire)
    }
    fn generation(&self) -> u32 {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }
    fn frame_current(&self, frame: &Self::Frame) -> bool {
        self.current() && frame.generation == self.generation()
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
        if !self.submit_ok.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(false);
        }
        self.sent.lock().unwrap().push(packet.to_vec());
        Ok(true)
    }
    fn allow_legacy_wrap(&self) -> bool {
        true
    }
}

fn test_epoch() -> MediaEpoch {
    MediaEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
    }
}

fn test_direct_loop<'a>(
    host: &'a RecordingHost,
    socket: &'a UdpSocket,
    audio_rx: &'a Receiver<TestFrame>,
    frames_per_packet: u8,
    rtp_sequence: u64,
    rtp_timestamp: u64,
) -> DirectLoop<'a, RecordingHost> {
    let epoch = test_epoch();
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
    DirectLoop {
        host,
        socket,
        audio: audio_rx,
        video: None,
        endpoint: socket.local_addr().unwrap(),
        epoch,
        started: Instant::now(),
        peer_idle_timeout: Duration::from_secs(30),
        own_member: 0,
        connection_id: 1,
        peer_member: 1,
        frames_per_packet,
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
        missing_audio_slots: 0,
        silence_half_slot: false,
        silence_active: false,
        rtp_sequence,
        rtp_timestamp,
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
    }
}

fn decode_sent_packets(sent: &[Vec<u8>]) -> Vec<(u16, u32, Vec<u16>)> {
    let epoch = test_epoch();
    let format = AudioFormat::new(16000, 1, 20).unwrap();
    let mut stream_decoder = OpusDecoder::new(format).unwrap();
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
    let mut order = RtpOrder::new();
    sent.iter()
        .map(|pkt| {
            let opened = peer_rx.open(epoch, pkt).unwrap().unwrap();
            let audio = audio_packet::parse_ordinary95(opened.payload()).unwrap();
            let admitted = order
                .admit(
                    audio.last_sequence,
                    audio.last_timestamp,
                    audio.primaries.len(),
                )
                .unwrap();
            assert_eq!(admitted.skip, 0);
            assert_eq!(admitted.gap, 0);
            let peaks = audio
                .primaries
                .iter()
                .map(|raw| {
                    // Verify continuous stream decoding succeeds and measure each
                    // frame's own encoded energy independently of decoder overlap-add.
                    let _ = stream_decoder.decode(raw).unwrap();
                    OpusDecoder::new(format)
                        .unwrap()
                        .decode(raw)
                        .unwrap()
                        .into_iter()
                        .map(i16::unsigned_abs)
                        .max()
                        .unwrap_or(0)
                })
                .collect();
            (audio.last_sequence, audio.last_timestamp, peaks)
        })
        .collect()
}

fn tone_frame(phase: usize) -> Vec<i16> {
    (0..320)
        .map(|i| {
            if ((i + phase) / 8).is_multiple_of(2) {
                8000
            } else {
                -8000
            }
        })
        .collect()
}

#[test]
fn direct_audio_send_wraps_rtp_sequence_and_timestamp_preserving_gap_tracking() {
    let host = RecordingHost::new();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (_tx, audio_rx) = std::sync::mpsc::channel::<TestFrame>();
    let mut loop_state = test_direct_loop(
        &host,
        &socket,
        &audio_rx,
        1,
        u64::from(u16::MAX - 1),
        u64::from(u32::MAX) - 319,
    );

    // Send 65534, 65535 -> rtp_sequence == 65536 (wire seq16 == 0).
    loop_state
        .send_audio_frame(TestFrame::new(vec![100; 320]))
        .unwrap();
    loop_state
        .send_audio_frame(TestFrame::new(vec![200; 320]))
        .unwrap();
    // A missing slot right at the wrap boundary must still advance rtp_timestamp (+320).
    loop_state.fill_missing_audio_slot().unwrap();
    loop_state
        .send_audio_frame(TestFrame::new(vec![300; 320]))
        .unwrap();
    loop_state
        .send_audio_frame(TestFrame::new(vec![400; 320]))
        .unwrap();

    let sent = host.sent.lock().unwrap();
    assert_eq!(sent.len(), 4);
    let parsed: Vec<(u16, u32)> = decode_sent_packets(&sent)
        .into_iter()
        .map(|(seq, ts, _)| (seq, ts))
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

#[test]
fn brief_missing_audio_slots_do_not_inject_silence_and_preserve_unpaired_speech() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (_tx, audio_rx) = std::sync::mpsc::channel::<TestFrame>();

    // fpp=1: up to SILENCE_KEEPALIVE_AFTER_SLOTS missing slots emit no silence.
    let host1 = RecordingHost::new();
    let mut loop1 = test_direct_loop(&host1, &socket, &audio_rx, 1, 10, 3200);
    loop1
        .send_audio_frame(TestFrame::new(tone_frame(0)))
        .unwrap();
    for _ in 0..SILENCE_KEEPALIVE_AFTER_SLOTS {
        loop1.fill_missing_audio_slot().unwrap();
    }
    assert_eq!(host1.sent.lock().unwrap().len(), 1);
    loop1
        .send_audio_frame(TestFrame::new(tone_frame(16)))
        .unwrap();
    let parsed1 = decode_sent_packets(&host1.sent.lock().unwrap());
    assert_eq!(parsed1.len(), 2);
    assert_eq!((parsed1[0].0, parsed1[0].1), (10, 3200));
    assert_eq!(
        (parsed1[1].0, parsed1[1].1),
        (11, 3200 + (1 + SILENCE_KEEPALIVE_AFTER_SLOTS as u32) * 320)
    );
    assert!(parsed1[1].2[0] > 500);

    // fpp=2: unpaired speech waits through MAX_PENDING_PAIR_GAP_SLOTS - 1 without silence.
    let host2 = RecordingHost::new();
    let mut loop2 = test_direct_loop(&host2, &socket, &audio_rx, 2, 0, 0);
    loop2
        .send_audio_frame(TestFrame::new(tone_frame(0)))
        .unwrap();
    for _ in 0..(MAX_PENDING_PAIR_GAP_SLOTS - 1) {
        loop2.fill_missing_audio_slot().unwrap();
    }
    assert!(host2.sent.lock().unwrap().is_empty());
    loop2
        .send_audio_frame(TestFrame::new(tone_frame(32)))
        .unwrap();
    let parsed2 = decode_sent_packets(&host2.sent.lock().unwrap());
    assert_eq!(parsed2.len(), 1);
    assert_eq!((parsed2[0].0, parsed2[0].1), (1, 320));
    assert!(parsed2[0].2.iter().all(|&peak| peak > 500));
}

#[test]
fn silence_keepalive_keeps_sequence_and_timestamp_continuous_when_speech_resumes() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (_tx, audio_rx) = std::sync::mpsc::channel::<TestFrame>();

    // fpp=1: speech -> grace + 2 silence packets -> resumed speech.
    let host1 = RecordingHost::new();
    let mut loop1 = test_direct_loop(&host1, &socket, &audio_rx, 1, 100, 32_000);
    loop1
        .send_audio_frame(TestFrame::new(tone_frame(0)))
        .unwrap();
    for _ in 0..(SILENCE_KEEPALIVE_AFTER_SLOTS + 2) {
        loop1.fill_missing_audio_slot().unwrap();
    }
    loop1
        .send_audio_frame(TestFrame::new(tone_frame(8)))
        .unwrap();
    let parsed1 = decode_sent_packets(&host1.sent.lock().unwrap());
    assert_eq!(parsed1.len(), 4);
    assert_eq!(
        parsed1.iter().map(|(s, t, _)| (*s, *t)).collect::<Vec<_>>(),
        vec![
            (100, 32_000),
            (101, 32_000 + 6 * 320),
            (102, 32_000 + 7 * 320),
            (103, 32_000 + 8 * 320),
        ]
    );
    assert!(parsed1[1].2[0] <= 4 && parsed1[2].2[0] <= 4);
    assert!(parsed1[3].2[0] > 500);

    // fpp=2 across u16::MAX wrap, including resuming mid-pair (silence_half_slot == true).
    let host2 = RecordingHost::new();
    let mut loop2 = test_direct_loop(
        &host2,
        &socket,
        &audio_rx,
        2,
        u64::from(u16::MAX - 3), // 65532
        10_000,
    );
    loop2
        .send_audio_frame(TestFrame::new(tone_frame(0)))
        .unwrap();
    loop2
        .send_audio_frame(TestFrame::new(tone_frame(4)))
        .unwrap();
    // 5 grace + 2 silence slots (emits pair 65534..=65535) + 1 silence half-slot.
    for _ in 0..(SILENCE_KEEPALIVE_AFTER_SLOTS + 3) {
        loop2.fill_missing_audio_slot().unwrap();
    }
    assert!(loop2.silence_half_slot);
    // Real speech resumes mid-pair: no silence mixed in, seq wraps cleanly to (0, 1).
    loop2
        .send_audio_frame(TestFrame::new(tone_frame(8)))
        .unwrap();
    loop2
        .send_audio_frame(TestFrame::new(tone_frame(12)))
        .unwrap();
    let parsed2 = decode_sent_packets(&host2.sent.lock().unwrap());
    assert_eq!(parsed2.len(), 3);
    assert_eq!(
        parsed2.iter().map(|(s, t, _)| (*s, *t)).collect::<Vec<_>>(),
        vec![
            (65533, 10_000 + 320),
            (65535, 10_000 + 8 * 320),
            (1, 10_000 + 11 * 320), // +320 for unemitted half-slot, +640 for real pair
        ]
    );
    assert!(parsed2[1].2.iter().all(|&peak| peak <= 4));
    assert!(parsed2[2].2.iter().all(|&peak| peak > 500));
}

#[test]
fn silence_keepalive_stops_on_hangup_and_discards_pre_mute_speech_on_generation_bump() {
    use std::sync::atomic::Ordering;
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (audio_tx, audio_rx) = std::sync::mpsc::channel::<TestFrame>();
    let host = RecordingHost::new();
    let mut loop_state = test_direct_loop(&host, &socket, &audio_rx, 2, 0, 0);

    // Queue one loud gen-1 frame as unpaired pending and another in the channel.
    loop_state
        .send_audio_frame(TestFrame::with_generation(1, tone_frame(0)))
        .unwrap();
    audio_tx
        .send(TestFrame::with_generation(1, tone_frame(4)))
        .unwrap();
    assert!(loop_state.pending.is_some());

    // Mute/interrupt bumps generation to 2: pre-mute frames must be discarded,
    // and subsequent keepalive slots must emit only silence.
    host.generation.store(2, Ordering::Release);
    loop_state.send_audio().unwrap();
    assert!(loop_state.pending.is_none());
    for _ in 0..(SILENCE_KEEPALIVE_AFTER_SLOTS + 2) {
        loop_state.fill_missing_audio_slot().unwrap();
    }
    let sent_after_mute = host.sent.lock().unwrap().len();
    assert_eq!(sent_after_mute, 1);
    let decoded = decode_sent_packets(&host.sent.lock().unwrap());
    assert!(decoded[0].2.iter().all(|&peak| peak <= 4));

    // Backpressure / rejected submit returns Ok(()) without sending.
    host.submit_ok.store(false, Ordering::Release);
    for _ in 0..2 {
        loop_state.fill_missing_audio_slot().unwrap();
    }
    assert_eq!(host.sent.lock().unwrap().len(), sent_after_mute);
    host.submit_ok.store(true, Ordering::Release);

    // Hang-up / stop (host.current() == false) stops silence emission immediately.
    host.current.store(false, Ordering::Release);
    for _ in 0..4 {
        loop_state.fill_missing_audio_slot().unwrap();
    }
    assert_eq!(host.sent.lock().unwrap().len(), sent_after_mute);
}
