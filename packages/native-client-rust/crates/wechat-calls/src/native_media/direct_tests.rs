use super::*;
#[test]
fn clearing_generation_discards_pending_and_resets_encoder_lookahead() {
    let format = AudioFormat::new(16000, 1, 20).unwrap();
    let mut encoder = OpusEncoder::new(format, 20_000).unwrap();
    let mut impulse = vec![0; 320];
    impulse[..160].fill(12_000);
    let old = encoder.encode(&impulse).unwrap();
    let mut pending = Some(old);
    let mut generation = 1;
    synchronize_encoder_generation(&mut encoder, &mut generation, &mut pending, 2).unwrap();
    assert_eq!(generation, 2);
    assert!(pending.is_none());
    let reset_zeros = encoder.encode(&[0; 320]).unwrap();
    let mut fresh = OpusEncoder::new(format, 20_000).unwrap();
    assert_eq!(reset_zeros, fresh.encode(&[0; 320]).unwrap());
    // Same-generation encoding keeps its ordinary stream state.
    pending = Some(vec![1]);
    synchronize_encoder_generation(&mut encoder, &mut generation, &mut pending, 2).unwrap();
    assert!(pending.is_some());
}

#[test]
fn direct_rx_timeline_advances_across_loss_and_dtx_pauses() {
    let mut tl = DirectRxAudioTimeline::new();
    let t0 = Instant::now();
    // Continuous frames advance cleanly by 320 samples (20 ms), regardless of sender RTP clock rate.
    assert_eq!(tl.admit_offsets(1, 0, 0, 100, t0), vec![1600]);
    assert_eq!(
        tl.admit_offsets(1, 0, 0, 120, t0 + Duration::from_millis(20)),
        vec![1920]
    );
    // Paired primary packet (2 frames) emits two contiguous 320-sample slots.
    assert_eq!(
        tl.admit_offsets(2, 0, 0, 160, t0 + Duration::from_millis(60)),
        vec![2240, 2560]
    );
    // 3 lost frames (gap = 3): advances cleanly past 3 missing slots (3 * 320 = 960).
    assert_eq!(
        tl.admit_offsets(1, 0, 3, 240, t0 + Duration::from_millis(140)),
        vec![3840]
    );
    // 3-second DTX silence pause: re-anchors monotonically to wall clock so live speech
    // resumes immediately without falling behind playback.
    assert_eq!(
        tl.admit_offsets(1, 0, 0, 3240, t0 + Duration::from_millis(3140)),
        vec![51_840]
    );
    // Next continuous frame follows smoothly from the re-anchored offset.
    assert_eq!(
        tl.admit_offsets(1, 0, 0, 3260, t0 + Duration::from_millis(3160)),
        vec![52_160]
    );
}

#[test]
#[expect(clippy::too_many_lines)]
fn early_handshake_bwe_flagged_idr_burst_is_drained_opened_and_reassembled() {
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    };
    use wechat_protocol::{
        calls::{
            audio_packet::MediaEpoch,
            relay::{encrypt_checkin, frame_outer, SelectedRelay},
            video_packet::{ReassembledVideoFrame, RsmVideoPacketizer, VideoWireCodec},
        },
        crypto, protobuf as p,
    };
    use zeroize::Zeroizing;

    struct DummyFrame(Vec<i16>);
    impl DirectAudioFrame for DummyFrame {
        fn generation(&self) -> u32 {
            1
        }
        fn samples(&self) -> &[i16] {
            &self.0
        }
    }
    struct CaptureHost {
        running: Arc<AtomicBool>,
        frames: Arc<Mutex<Vec<ReassembledVideoFrame>>>,
    }
    impl DirectMediaHost for CaptureHost {
        type Frame = DummyFrame;
        fn current(&self) -> bool {
            self.running.load(Ordering::Acquire)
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
            socket: &UdpSocket,
            endpoint: SocketAddr,
            packet: &[u8],
            _frames: &[&Self::Frame],
        ) -> Result<bool> {
            socket.send_to(packet, endpoint)?;
            Ok(true)
        }
        fn receive_video(&self, frame: ReassembledVideoFrame) -> Result<()> {
            self.frames.lock().unwrap().push(frame);
            self.running.store(false, Ordering::Release);
            Ok(())
        }
    }

    let key = [0x42u8; 32];
    let room_id = 77u64;
    let room_key = 99u64;
    let epoch = MediaEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
    };

    let mut h264_idr = Vec::new();
    h264_idr.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x64, 0x00, 0x16, 0xac, 0xd2]);
    h264_idr.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xee, 0x3c, 0x80]);
    h264_idr.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88]);
    h264_idr.extend((0..360u16).map(|i| (i.wrapping_mul(17) & 0xff) as u8));

    let mut tx_video = RsmVideoPacketizer::new(7, 1)
        .with_orientation(5)
        .with_chunk_bytes(100)
        .unwrap();
    let mut rsm_pkts = tx_video
        .packetize(VideoWireCodec::H264, &h264_idr, 1234, 15, 500)
        .unwrap();
    // Mark the initial IDR packets with the mobile BWE probe bit (hdr[13] |= 0x10).
    for pkt in rsm_pkts.iter_mut().take(3) {
        pkt[3 + 13] |= 0x10;
    }

    let mut peer_chan = Live96::new(
        key,
        room_key,
        MediaContext {
            room_id,
            own_member: 7,
            peer_member: 3,
            connection_id: 1,
        },
        epoch,
    )
    .unwrap();
    peer_chan
        .authorize_transmit(
            epoch,
            TransmitScope::VerifiedGeneration { key_generation: 1 },
        )
        .unwrap();
    let early_probe = peer_chan.seal_probe_init(epoch, 0).unwrap();
    let early_video_datagrams: Vec<Vec<u8>> = rsm_pkts
        .iter()
        .map(|pkt| peer_chan.seal_video(epoch, 0, 1, true, pkt).unwrap())
        .collect();

    let running = Arc::new(AtomicBool::new(true));
    let peer_running = running.clone();
    let frames = Arc::new(Mutex::new(Vec::new()));
    let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = server.local_addr().unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let peer_thread = thread::spawn(move || {
        let checkin_key: [u8; 16] = crypto::md5(&room_key.to_le_bytes()).try_into().unwrap();
        let relay_reply = |cmd: u64, body: &[u8]| -> Vec<u8> {
            let public = p::message(&[p::uint(1, cmd), p::uint(2, 3), p::uint(3, 0)]).unwrap();
            let header =
                p::message(&[p::bytes(1, &public), p::uint(2, room_id), p::uint(3, 10)]).unwrap();
            let rand = vec![5; (8 - (body.len() + 10) % 8) % 8 + 3];
            let cipher = encrypt_checkin(body, &checkin_key, &rand).unwrap();
            frame_outer(
                &p::message(&[
                    p::bytes(1, &header),
                    p::uint(2, cipher.len() as u64),
                    p::bytes(3, &cipher),
                ])
                .unwrap(),
            )
            .unwrap()
        };
        let mut buf = [0u8; 8198];
        let (_n, src) = server.recv_from(&mut buf).unwrap();
        let resp = p::message(&[
            p::uint(1, 0),
            p::uint(2, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
            p::uint(3, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
            p::uint(4, u64::from(src.port())),
            p::uint(5, u64::from(endpoint.port())),
            p::uint(6, 1),
            p::uint(7, 0),
            p::uint(8, 2),
            p::uint(9, 1),
            p::bytes(12, b"127.0.0.1"),
            p::bytes(13, b"127.0.0.1"),
            p::uint(14, 0),
        ])
        .unwrap();
        server.send_to(&relay_reply(0x1002, &resp), src).unwrap();
        // Send peer 0x70 seq=0 probe + early BWE-flagged IDR burst BEFORE 0x1004 Ready.
        server.send_to(&early_probe, src).unwrap();
        for datagram in &early_video_datagrams {
            server.send_to(datagram, src).unwrap();
        }
        let (_n2, src2) = server.recv_from(&mut buf).unwrap();
        assert_eq!(src2, src);
        let ready = p::message(&[
            p::uint(1, 0),
            p::uint(2, room_id),
            p::uint(3, 0),
            p::uint(5, 3),
            p::uint(6, 1),
            p::uint(7, 0),
        ])
        .unwrap();
        server.send_to(&relay_reply(0x1004, &ready), src).unwrap();
        // Keep the UDP socket bound until the client finishes draining so Windows
        // does not surface ICMP Port Unreachable (WSAECONNRESET) on outbound probes.
        let deadline = Instant::now() + Duration::from_secs(3);
        while peer_running.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    });

    let host = CaptureHost {
        running: running.clone(),
        frames: frames.clone(),
    };
    let (_audio_tx, audio_rx) = mpsc::channel();
    let media = NegotiatedMedia {
        relay: SelectedRelay {
            room_id,
            room_key,
            own_member: 3,
            connection_id: 1,
            endpoint,
            media_key: Zeroizing::new(key),
            merge_mode: false,
        },
        peer_member: 7,
        frames_per_packet: 1,
        video_enabled: true,
        video_dec_cap_mask: 0x1d,
        video_enc_mask: 0x1d,
        video_rotate_param: None,
    };
    run_direct_media_with_video(
        &host,
        DirectMediaOptions {
            epoch,
            peer_idle_timeout: Duration::from_secs(3),
        },
        media,
        audio_rx,
        None,
    )
    .unwrap();
    peer_thread.join().unwrap();

    let delivered = frames.lock().unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].codec, VideoWireCodec::H264);
    assert!(delivered[0].is_keyframe);
    assert!(delivered[0].has_codec_config);
    assert_eq!(delivered[0].orientation, 5);
    assert_eq!(delivered[0].payload, h264_idr);
}

/// A sender may wait for our first P2S before sending any video, so it must not wait for
/// the sender's first packet.
#[test]
fn video_calls_report_p2s_before_any_video_arrives() {
    assert!(reports_p2s_without_video(true));
    // Not for an audio-only client, or while the peer's camera is off.
    assert!(!reports_p2s_without_video(false));
}

/// Whether a video call whose peer sends nothing sends P2S before the peer idle timeout.
#[expect(clippy::too_many_lines)]
fn reports_p2s_without_video(wants_peer_video: bool) -> bool {
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    };
    use wechat_protocol::{
        calls::{
            audio_packet::MediaEpoch,
            relay::{encrypt_checkin, frame_outer, SelectedRelay},
            video_packet::ReassembledVideoFrame,
        },
        crypto, protobuf as p,
    };
    use zeroize::Zeroizing;

    struct DummyFrame;
    impl DirectAudioFrame for DummyFrame {
        fn generation(&self) -> u32 {
            1
        }
        fn samples(&self) -> &[i16] {
            &[]
        }
    }
    /// Stops the call at the first P2S datagram (`packed_kind` 0x30).
    struct ReportHost {
        running: Arc<AtomicBool>,
        reported: Arc<AtomicBool>,
        wants_peer_video: bool,
    }
    impl DirectMediaHost for ReportHost {
        type Frame = DummyFrame;
        fn current(&self) -> bool {
            self.running.load(Ordering::Acquire)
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
            socket: &UdpSocket,
            endpoint: SocketAddr,
            packet: &[u8],
            _frames: &[&Self::Frame],
        ) -> Result<bool> {
            socket.send_to(packet, endpoint)?;
            if packet[0] == 0x96 && packet[14] == 0x30 {
                self.reported.store(true, Ordering::Release);
                self.running.store(false, Ordering::Release);
            }
            Ok(true)
        }
        fn wants_peer_video(&self) -> bool {
            self.wants_peer_video
        }
        fn receive_video(&self, _frame: ReassembledVideoFrame) -> Result<()> {
            Ok(())
        }
    }

    let room_id = 77u64;
    let room_key = 99u64;
    let running = Arc::new(AtomicBool::new(true));
    let reported = Arc::new(AtomicBool::new(false));
    let peer_running = running.clone();
    let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = server.local_addr().unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let peer_thread = thread::spawn(move || {
        let checkin_key: [u8; 16] = crypto::md5(&room_key.to_le_bytes()).try_into().unwrap();
        let relay_reply = |cmd: u64, body: &[u8]| -> Vec<u8> {
            let public = p::message(&[p::uint(1, cmd), p::uint(2, 3), p::uint(3, 0)]).unwrap();
            let header =
                p::message(&[p::bytes(1, &public), p::uint(2, room_id), p::uint(3, 10)]).unwrap();
            let rand = vec![5; (8 - (body.len() + 10) % 8) % 8 + 3];
            let cipher = encrypt_checkin(body, &checkin_key, &rand).unwrap();
            frame_outer(
                &p::message(&[
                    p::bytes(1, &header),
                    p::uint(2, cipher.len() as u64),
                    p::bytes(3, &cipher),
                ])
                .unwrap(),
            )
            .unwrap()
        };
        let mut buf = [0u8; 8198];
        let (_n, src) = server.recv_from(&mut buf).unwrap();
        let resp = p::message(&[
            p::uint(1, 0),
            p::uint(2, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
            p::uint(3, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
            p::uint(4, u64::from(src.port())),
            p::uint(5, u64::from(endpoint.port())),
            p::uint(6, 1),
            p::uint(7, 0),
            p::uint(8, 2),
            p::uint(9, 1),
            p::bytes(12, b"127.0.0.1"),
            p::bytes(13, b"127.0.0.1"),
            p::uint(14, 0),
        ])
        .unwrap();
        server.send_to(&relay_reply(0x1002, &resp), src).unwrap();
        let _ = server.recv_from(&mut buf).unwrap();
        let ready = p::message(&[
            p::uint(1, 0),
            p::uint(2, room_id),
            p::uint(3, 0),
            p::uint(5, 3),
            p::uint(6, 1),
            p::uint(7, 0),
        ])
        .unwrap();
        server.send_to(&relay_reply(0x1004, &ready), src).unwrap();
        // The peer sends no media at all.
        let deadline = Instant::now() + Duration::from_secs(3);
        while peer_running.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    });

    let host = ReportHost {
        running: running.clone(),
        reported: reported.clone(),
        wants_peer_video,
    };
    let (_audio_tx, audio_rx) = mpsc::channel();
    let media = NegotiatedMedia {
        relay: SelectedRelay {
            room_id,
            room_key,
            own_member: 3,
            connection_id: 1,
            endpoint,
            media_key: Zeroizing::new([0x42u8; 32]),
            merge_mode: false,
        },
        peer_member: 7,
        frames_per_packet: 1,
        video_enabled: true,
        video_dec_cap_mask: 0x1d,
        video_enc_mask: 0x1d,
        video_rotate_param: None,
    };
    let result = run_direct_media_with_video(
        &host,
        DirectMediaOptions {
            epoch: MediaEpoch {
                account_generation: 1,
                logout_epoch: 0,
                call_generation: 1,
                key_generation: 1,
            },
            peer_idle_timeout: Duration::from_secs(1),
        },
        media,
        audio_rx,
        None,
    );
    running.store(false, Ordering::Release);
    peer_thread.join().unwrap();
    let reported = reported.load(Ordering::Acquire);
    if !reported {
        // The call ran until the peer's silence ended it; it didn't fail earlier.
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Call peer activity timed out"));
    }
    reported
}

#[test]
#[expect(clippy::too_many_lines)]
fn preconnected_relay_delivers_buffered_seq0_idr_without_second_checkin() {
    use super::super::preconnect_relay;
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    };
    use wechat_protocol::{
        calls::{
            audio_packet::MediaEpoch,
            relay::{encrypt_checkin, frame_outer, RelayTarget, SelectedRelay},
            video_packet::{ReassembledVideoFrame, RsmVideoPacketizer, VideoWireCodec},
        },
        crypto, protobuf as p,
    };
    use zeroize::Zeroizing;

    struct DummyFrame(Vec<i16>);
    impl DirectAudioFrame for DummyFrame {
        fn generation(&self) -> u32 {
            1
        }
        fn samples(&self) -> &[i16] {
            &self.0
        }
    }
    struct CaptureHost {
        running: Arc<AtomicBool>,
        frames: Arc<Mutex<Vec<ReassembledVideoFrame>>>,
    }
    impl DirectMediaHost for CaptureHost {
        type Frame = DummyFrame;
        fn current(&self) -> bool {
            self.running.load(Ordering::Acquire)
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
            socket: &UdpSocket,
            endpoint: SocketAddr,
            packet: &[u8],
            _frames: &[&Self::Frame],
        ) -> Result<bool> {
            socket.send_to(packet, endpoint)?;
            Ok(true)
        }
        fn receive_video(&self, frame: ReassembledVideoFrame) -> Result<()> {
            self.frames.lock().unwrap().push(frame);
            self.running.store(false, Ordering::Release);
            Ok(())
        }
    }

    let key = [0x55u8; 32];
    let room_id = 88u64;
    let room_key = 101u64;
    let epoch = MediaEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
    };
    let relay_epoch = RelayEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
        socket_generation: 1,
        attempt_id: 1,
    };

    let mut h264_idr = Vec::new();
    h264_idr.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x64, 0x00, 0x16, 0xac, 0xd2]);
    h264_idr.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xee, 0x3c, 0x80]);
    h264_idr.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88]);
    h264_idr.extend((0..200u16).map(|i| (i & 0xff) as u8));

    let mut tx_video = RsmVideoPacketizer::new(7, 1)
        .with_orientation(1)
        .with_chunk_bytes(100)
        .unwrap();
    let rsm_pkts = tx_video
        .packetize(VideoWireCodec::H264, &h264_idr, 100, 15, 500)
        .unwrap();

    let mut peer_chan = Live96::new(
        key,
        room_key,
        MediaContext {
            room_id,
            own_member: 7,
            peer_member: 3,
            connection_id: 1,
        },
        epoch,
    )
    .unwrap();
    peer_chan
        .authorize_transmit(
            epoch,
            TransmitScope::VerifiedGeneration { key_generation: 1 },
        )
        .unwrap();
    let idr_datagrams: Vec<Vec<u8>> = rsm_pkts
        .iter()
        .map(|pkt| peer_chan.seal_video(epoch, 0, 1, true, pkt).unwrap())
        .collect();

    let running = Arc::new(AtomicBool::new(true));
    let peer_running = running.clone();
    let checkins = Arc::new(AtomicUsize::new(0));
    let peer_checkins = checkins.clone();
    let (idr_sent_tx, idr_sent_rx) = mpsc::channel();
    let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = server.local_addr().unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();

    let peer_thread = thread::spawn(move || {
        let checkin_key: [u8; 16] = crypto::md5(&room_key.to_le_bytes()).try_into().unwrap();
        let relay_reply = |cmd: u64, body: &[u8]| -> Vec<u8> {
            let public = p::message(&[p::uint(1, cmd), p::uint(2, 3), p::uint(3, 0)]).unwrap();
            let header =
                p::message(&[p::bytes(1, &public), p::uint(2, room_id), p::uint(3, 10)]).unwrap();
            let rand = vec![5; (8 - (body.len() + 10) % 8) % 8 + 3];
            let cipher = encrypt_checkin(body, &checkin_key, &rand).unwrap();
            frame_outer(
                &p::message(&[
                    p::bytes(1, &header),
                    p::uint(2, cipher.len() as u64),
                    p::bytes(3, &cipher),
                ])
                .unwrap(),
            )
            .unwrap()
        };
        let mut buf = [0u8; 8198];
        let (_n, src) = server.recv_from(&mut buf).unwrap();
        peer_checkins.fetch_add(1, Ordering::AcqRel);
        let resp = p::message(&[
            p::uint(1, 0),
            p::uint(2, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
            p::uint(3, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
            p::uint(4, u64::from(src.port())),
            p::uint(5, u64::from(endpoint.port())),
            p::uint(6, 1),
            p::uint(7, 0),
            p::uint(8, 2),
            p::uint(9, 1),
            p::bytes(12, b"127.0.0.1"),
            p::bytes(13, b"127.0.0.1"),
            p::uint(14, 0),
        ])
        .unwrap();
        server.send_to(&relay_reply(0x1002, &resp), src).unwrap();
        let (_n2, src2) = server.recv_from(&mut buf).unwrap();
        assert_eq!(src2, src);
        peer_checkins.fetch_add(1, Ordering::AcqRel);
        let ready = p::message(&[
            p::uint(1, 0),
            p::uint(2, room_id),
            p::uint(3, 0),
            p::uint(5, 3),
            p::uint(6, 1),
            p::uint(7, 0),
        ])
        .unwrap();
        server.send_to(&relay_reply(0x1004, &ready), src).unwrap();
        // Stream caller's opening seq=0 IDR to the already-preconnected socket
        // BEFORE run_direct_media_with_preconnected_relay even begins.
        for dg in &idr_datagrams {
            server.send_to(dg, src).unwrap();
        }
        let _ = idr_sent_tx.send(());
        let _ = server.set_nonblocking(true);
        let deadline = Instant::now() + Duration::from_secs(3);
        while peer_running.load(Ordering::Acquire) && Instant::now() < deadline {
            if let Ok((n, _)) = server.recv_from(&mut buf) {
                if n > 0 && buf[0] == 0xd5 {
                    peer_checkins.fetch_add(1, Ordering::AcqRel);
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    });

    let target = RelayTarget {
        room_id,
        room_key,
        own_member: 3,
        connection_id: 1,
        endpoint,
        merge_mode: false,
    };
    let mut preconnected = preconnect_relay(
        &target,
        relay_epoch,
        Instant::now(),
        || true,
        |socket, dest, pkt| {
            socket.send_to(pkt, dest)?;
            Ok(())
        },
    )
    .unwrap();
    idr_sent_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    preconnected.drain_early_packets();
    assert_eq!(preconnected.early_packet_count(), rsm_pkts.len());

    let frames = Arc::new(Mutex::new(Vec::new()));
    let host = CaptureHost {
        running: running.clone(),
        frames: frames.clone(),
    };
    let (_audio_tx, audio_rx) = mpsc::channel();
    let media = NegotiatedMedia {
        relay: SelectedRelay {
            room_id,
            room_key,
            own_member: 3,
            connection_id: 1,
            endpoint,
            media_key: Zeroizing::new(key),
            merge_mode: false,
        },
        peer_member: 7,
        frames_per_packet: 1,
        video_enabled: true,
        video_dec_cap_mask: 0x1d,
        video_enc_mask: 0x1d,
        video_rotate_param: None,
    };
    run_direct_media_with_preconnected_relay(
        &host,
        DirectMediaOptions {
            epoch,
            peer_idle_timeout: Duration::from_secs(3),
        },
        media,
        audio_rx,
        None,
        Some(preconnected),
    )
    .unwrap();
    peer_thread.join().unwrap();

    // Only the 2 ringing CheckIn packets were ever sent (no duplicate CheckIn after Join).
    assert_eq!(checkins.load(Ordering::Acquire), 2);
    let delivered = frames.lock().unwrap();
    assert_eq!(delivered.len(), 1);
    assert!(delivered[0].is_keyframe);
    assert!(delivered[0].has_codec_config);
    assert_eq!(delivered[0].payload, h264_idr);
}

fn spawn_checkin_only_relay(
    room_id: u64,
    room_key: u64,
) -> (std::net::SocketAddr, thread::JoinHandle<()>) {
    use wechat_protocol::{
        calls::relay::{encrypt_checkin, frame_outer},
        crypto, protobuf as p,
    };
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    let endpoint = server.local_addr().unwrap();
    let checkin_key: [u8; 16] = crypto::md5(&room_key.to_le_bytes()).try_into().unwrap();
    let handle = thread::spawn(move || {
        let reply = |cmd: u64, body: &[u8]| -> Vec<u8> {
            let public = p::message(&[p::uint(1, cmd), p::uint(2, 3), p::uint(3, 0)]).unwrap();
            let header =
                p::message(&[p::bytes(1, &public), p::uint(2, room_id), p::uint(3, 10)]).unwrap();
            let rand = vec![5; (8 - (body.len() + 10) % 8) % 8 + 3];
            let cipher = encrypt_checkin(body, &checkin_key, &rand).unwrap();
            frame_outer(
                &p::message(&[
                    p::bytes(1, &header),
                    p::uint(2, cipher.len() as u64),
                    p::bytes(3, &cipher),
                ])
                .unwrap(),
            )
            .unwrap()
        };
        let mut buf = [0u8; 8198];
        let (_n, src) = server.recv_from(&mut buf).unwrap();
        let resp = p::message(&[
            p::uint(1, 0),
            p::uint(2, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
            p::uint(3, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
            p::uint(4, u64::from(src.port())),
            p::uint(5, u64::from(endpoint.port())),
            p::uint(6, 1),
            p::uint(7, 0),
            p::uint(8, 2),
            p::uint(9, 1),
            p::bytes(12, b"127.0.0.1"),
            p::bytes(13, b"127.0.0.1"),
            p::uint(14, 0),
        ])
        .unwrap();
        server.send_to(&reply(0x1002, &resp), src).unwrap();
        let (_n2, src2) = server.recv_from(&mut buf).unwrap();
        let ready = p::message(&[
            p::uint(1, 0),
            p::uint(2, room_id),
            p::uint(3, 0),
            p::uint(5, 3),
            p::uint(6, 1),
            p::uint(7, 0),
        ])
        .unwrap();
        server.send_to(&reply(0x1004, &ready), src2).unwrap();
    });
    (endpoint, handle)
}

#[test]
fn stop_after_connected_during_initial_probe_exits_cleanly() {
    use super::super::relay::preconnect_relay;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use wechat_protocol::calls::{audio_packet::MediaEpoch, relay::RelayTarget};
    use zeroize::Zeroizing;

    struct DummyAudioFrame;
    impl DirectAudioFrame for DummyAudioFrame {
        fn generation(&self) -> u32 {
            1
        }
        fn samples(&self) -> &[i16] {
            &[]
        }
    }
    struct StopOnConnectedHost(AtomicBool);
    impl DirectMediaHost for StopOnConnectedHost {
        type Frame = DummyAudioFrame;
        fn current(&self) -> bool {
            self.0.load(Ordering::Acquire)
        }
        fn generation(&self) -> u32 {
            1
        }
        fn frame_current(&self, _frame: &Self::Frame) -> bool {
            true
        }
        fn connected(&self) -> Result<()> {
            self.0.store(false, Ordering::Release);
            Ok(())
        }
        fn receive_pcm(&self, _samples: &[i16]) -> Result<()> {
            Ok(())
        }
        fn record(&self, _metric: MediaMetric, _count: u64) {}
        fn submit(
            &self,
            _socket: &UdpSocket,
            _endpoint: std::net::SocketAddr,
            _packet: &[u8],
            _frames: &[&Self::Frame],
        ) -> Result<bool> {
            Ok(self.current())
        }
    }

    let (room_id, room_key) = (88u64, 101u64);
    let epoch = MediaEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
    };
    let relay_epoch = RelayEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
        socket_generation: 1,
        attempt_id: 1,
    };
    let (endpoint, peer_thread) = spawn_checkin_only_relay(room_id, room_key);
    let target = RelayTarget {
        room_id,
        room_key,
        own_member: 3,
        connection_id: 1,
        endpoint,
        merge_mode: false,
    };
    let preconnected = preconnect_relay(
        &target,
        relay_epoch,
        Instant::now(),
        || true,
        |socket, dest, pkt| {
            socket.send_to(pkt, dest)?;
            Ok(())
        },
    )
    .unwrap();
    peer_thread.join().unwrap();

    let host = StopOnConnectedHost(AtomicBool::new(true));
    let (_audio_tx, audio_rx) = mpsc::channel();
    let media = NegotiatedMedia {
        relay: SelectedRelay {
            room_id,
            room_key,
            own_member: 3,
            connection_id: 1,
            endpoint,
            media_key: Zeroizing::new([0x33u8; 32]),
            merge_mode: false,
        },
        peer_member: 7,
        frames_per_packet: 1,
        video_enabled: false,
        video_dec_cap_mask: 0,
        video_enc_mask: 0,
        video_rotate_param: None,
    };
    run_direct_media_with_preconnected_relay(
        &host,
        DirectMediaOptions {
            epoch,
            peer_idle_timeout: Duration::from_secs(3),
        },
        media,
        audio_rx,
        None,
        Some(preconnected),
    )
    .unwrap();
}

fn spawn_two_peer_relay(
    room_id: u64,
    room_key: u64,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> (std::net::SocketAddr, thread::JoinHandle<()>) {
    use std::collections::HashMap;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::sync::atomic::Ordering;
    use wechat_protocol::{
        calls::relay::{decrypt_checkin, encrypt_checkin, frame_outer, unframe_outer},
        crypto, protobuf as p,
    };

    let relay_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    relay_sock
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    let endpoint = relay_sock.local_addr().unwrap();
    let checkin_key: [u8; 16] = crypto::md5(&room_key.to_le_bytes()).try_into().unwrap();
    let relay_reply = move |cmd: u64, body: &[u8]| -> Vec<u8> {
        let public = p::message(&[p::uint(1, cmd), p::uint(2, 3), p::uint(3, 0)]).unwrap();
        let header =
            p::message(&[p::bytes(1, &public), p::uint(2, room_id), p::uint(3, 10)]).unwrap();
        let rand = vec![5; (8 - (body.len() + 10) % 8) % 8 + 3];
        let cipher = encrypt_checkin(body, &checkin_key, &rand).unwrap();
        frame_outer(
            &p::message(&[
                p::bytes(1, &header),
                p::uint(2, cipher.len() as u64),
                p::bytes(3, &cipher),
            ])
            .unwrap(),
        )
        .unwrap()
    };
    let handle = thread::spawn(move || {
        let mut buf = [0u8; 8198];
        let mut stages: HashMap<SocketAddr, (u64, u8)> = HashMap::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
            let Ok((n, src)) = relay_sock.recv_from(&mut buf) else {
                continue;
            };
            if n >= 6 && buf[0] == 0xd5 {
                let outer = p::decode(unframe_outer(&buf[..n]).unwrap()).unwrap();
                let plain =
                    decrypt_checkin(p::data(&outer, 3).unwrap(), &checkin_key, 4096).unwrap();
                let req = p::decode(&plain).unwrap();
                let member = p::scalar(&req, 8).unwrap();
                let entry = stages.entry(src).or_insert((member, 0));
                if entry.1 == 0 {
                    entry.1 = 1;
                    let resp = p::message(&[
                        p::uint(1, 0),
                        p::uint(2, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
                        p::uint(3, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
                        p::uint(4, u64::from(src.port())),
                        p::uint(5, u64::from(endpoint.port())),
                        p::uint(6, 1),
                        p::uint(7, 0),
                        p::uint(8, 2),
                        p::uint(9, 1),
                        p::bytes(12, b"127.0.0.1"),
                        p::bytes(13, b"127.0.0.1"),
                        p::uint(14, 0),
                    ])
                    .unwrap();
                    let _ = relay_sock.send_to(&relay_reply(0x1002, &resp), src);
                } else {
                    entry.1 = 2;
                    let ready = p::message(&[
                        p::uint(1, 0),
                        p::uint(2, room_id),
                        p::uint(3, 0),
                        p::uint(5, member),
                        p::uint(6, 1),
                        p::uint(7, 0),
                    ])
                    .unwrap();
                    let _ = relay_sock.send_to(&relay_reply(0x1004, &ready), src);
                }
                continue;
            }
            for (&dst, &(_, stage)) in &stages {
                if dst != src && stage >= 2 {
                    let _ = relay_sock.send_to(&buf[..n], dst);
                }
            }
        }
    });
    (endpoint, handle)
}

struct KeepaliveFrame(Vec<i16>);
impl DirectAudioFrame for KeepaliveFrame {
    fn generation(&self) -> u32 {
        1
    }
    fn samples(&self) -> &[i16] {
        &self.0
    }
}

struct SilentPeerHost {
    running: std::sync::Arc<std::sync::atomic::AtomicBool>,
    rx_frames: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    max_abs: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl DirectMediaHost for SilentPeerHost {
    type Frame = KeepaliveFrame;
    fn current(&self) -> bool {
        self.running.load(std::sync::atomic::Ordering::Acquire)
    }
    fn generation(&self) -> u32 {
        1
    }
    fn frame_current(&self, _: &Self::Frame) -> bool {
        true
    }
    fn connected(&self) -> anyhow::Result<()> {
        Ok(())
    }
    fn receive_pcm(&self, samples: &[i16]) -> anyhow::Result<()> {
        let peak = samples
            .iter()
            .map(|&s| usize::from(s.unsigned_abs()))
            .max()
            .unwrap_or(0);
        self.max_abs
            .fetch_max(peak, std::sync::atomic::Ordering::AcqRel);
        self.rx_frames
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(())
    }
    fn record(&self, _: MediaMetric, _: u64) {}
    fn submit(
        &self,
        socket: &UdpSocket,
        endpoint: std::net::SocketAddr,
        packet: &[u8],
        _: &[&Self::Frame],
    ) -> anyhow::Result<bool> {
        socket.send_to(packet, endpoint)?;
        Ok(true)
    }
    fn wants_peer_video(&self) -> bool {
        false
    }
}

fn run_silent_direct_pair(frames_per_packet: u8, video_enabled: bool) {
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    };
    use wechat_protocol::calls::audio_packet::MediaEpoch;
    use zeroize::Zeroizing;

    let tag = u64::from(frames_per_packet) * 10 + u64::from(video_enabled);
    let room_id = 910_000 + tag;
    let room_key = 920_000 + tag;
    let key = [0x5au8; 32];
    let epoch = MediaEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
    };
    let relay_stop = Arc::new(AtomicBool::new(false));
    let (endpoint, relay_thread) = spawn_two_peer_relay(room_id, room_key, relay_stop.clone());

    let running = Arc::new(AtomicBool::new(true));
    let rx_a = Arc::new(AtomicUsize::new(0));
    let rx_b = Arc::new(AtomicUsize::new(0));
    let peak_a = Arc::new(AtomicUsize::new(0));
    let peak_b = Arc::new(AtomicUsize::new(0));

    let spawn_peer = |own_member: u16,
                      peer_member: u16,
                      rx_frames: Arc<AtomicUsize>,
                      max_abs: Arc<AtomicUsize>| {
        let running = running.clone();
        thread::spawn(move || {
            let host = SilentPeerHost {
                running,
                rx_frames,
                max_abs,
            };
            let (_audio_tx, audio_rx) = mpsc::channel();
            let media = NegotiatedMedia {
                relay: SelectedRelay {
                    room_id,
                    room_key,
                    own_member,
                    connection_id: 1,
                    endpoint,
                    media_key: Zeroizing::new(key),
                    merge_mode: false,
                },
                peer_member,
                frames_per_packet,
                video_enabled,
                video_dec_cap_mask: if video_enabled { 0x1d } else { 0 },
                video_enc_mask: if video_enabled { 0x1d } else { 0 },
                video_rotate_param: None,
            };
            run_direct_media(
                &host,
                DirectMediaOptions {
                    epoch,
                    peer_idle_timeout: Duration::from_secs(2),
                },
                media,
                audio_rx,
            )
        })
    };

    let peer_a = spawn_peer(3, 7, rx_a.clone(), peak_a.clone());
    let peer_b = spawn_peer(7, 3, rx_b.clone(), peak_b.clone());

    // 110 decoded 20 ms silence frames (~2.2 s) proves both sides kept renewing
    // peer activity past the 2 s peer_idle_timeout with no supplied local audio.
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if rx_a.load(Ordering::Acquire) >= 110 && rx_b.load(Ordering::Acquire) >= 110 {
            break;
        }
        if peer_a.is_finished() || peer_b.is_finished() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    running.store(false, Ordering::Release);
    let res_a = peer_a.join().unwrap();
    let res_b = peer_b.join().unwrap();
    relay_stop.store(true, Ordering::Release);
    relay_thread.join().unwrap();

    res_a.expect("peer A should stay connected past peer_idle_timeout");
    res_b.expect("peer B should stay connected past peer_idle_timeout");
    assert!(
        rx_a.load(Ordering::Acquire) >= 110 && rx_b.load(Ordering::Acquire) >= 110,
        "expected >= 110 silence frames both ways (fpp={frames_per_packet}, video={video_enabled}), got a={} b={}",
        rx_a.load(Ordering::Acquire),
        rx_b.load(Ordering::Acquire)
    );
    assert!(
        peak_a.load(Ordering::Acquire) <= 4 && peak_b.load(Ordering::Acquire) <= 4,
        "expected near-silent PCM, got peak_a={} peak_b={}",
        peak_a.load(Ordering::Acquire),
        peak_b.load(Ordering::Acquire)
    );
}

#[test]
fn two_direct_peers_stay_alive_past_idle_timeout_without_local_audio() {
    let t1 = thread::spawn(|| run_silent_direct_pair(1, false));
    let t2 = thread::spawn(|| run_silent_direct_pair(2, false));
    let t3 = thread::spawn(|| run_silent_direct_pair(1, true));
    t1.join().unwrap();
    t2.join().unwrap();
    t3.join().unwrap();
}
