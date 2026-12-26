use super::{
    run_direct_media_with_video, DirectAudioFrame, DirectMediaHost, DirectMediaOptions,
    DirectVideoTx, MediaMetric,
};
use crate::{
    audio::{AudioEncoder, AudioFormat},
    opus::OpusEncoder,
    session::NegotiatedMedia,
};
use anyhow::Result;
use std::{
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use wechat_protocol::{
    calls::{
        audio_packet::{self, Live96, MediaContext, MediaEpoch, TransmitScope},
        relay::{encrypt_checkin, frame_outer, SelectedRelay},
        video_packet::{
            classify_video_channel_payload, encode_video_nack, parse_rsm_packet_header,
            RsmIngestOutcome, RsmVideoReassembler, VideoChannelPayload, VideoWireCodec,
        },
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

struct BackpressureHost {
    running: Arc<AtomicBool>,
    allow_video: Arc<AtomicBool>,
    peer_audio_received: Arc<AtomicBool>,
    sent_audio_packets: Arc<AtomicUsize>,
    blocked_video_datagrams: Arc<Mutex<Vec<Vec<u8>>>>,
    sent_video_datagrams: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl DirectMediaHost for BackpressureHost {
    type Frame = DummyFrame;

    fn current(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }
    fn generation(&self) -> u32 {
        1
    }
    fn video_generation(&self) -> u32 {
        1
    }
    fn frame_current(&self, _frame: &Self::Frame) -> bool {
        true
    }
    fn connected(&self) -> Result<()> {
        Ok(())
    }
    fn receive_pcm(&self, _samples: &[i16]) -> Result<()> {
        self.peer_audio_received.store(true, Ordering::Release);
        Ok(())
    }
    fn record(&self, _metric: MediaMetric, _count: u64) {}
    fn submit(
        &self,
        socket: &UdpSocket,
        endpoint: SocketAddr,
        packet: &[u8],
        frames: &[&Self::Frame],
    ) -> Result<bool> {
        let is_video = frames.is_empty()
            && packet.len() > 14
            && matches!(packet[0], 0x96 | 0x98)
            && (packet[14] & 0xf0) == 0x20;
        if is_video {
            if !self.allow_video.load(Ordering::Acquire) {
                self.blocked_video_datagrams
                    .lock()
                    .unwrap()
                    .push(packet.to_vec());
                return Ok(false);
            }
            socket.send_to(packet, endpoint)?;
            self.sent_video_datagrams
                .lock()
                .unwrap()
                .push(packet.to_vec());
            return Ok(true);
        }
        socket.send_to(packet, endpoint)?;
        if !frames.is_empty() {
            self.sent_audio_packets.fetch_add(1, Ordering::AcqRel);
        }
        Ok(true)
    }
}

struct PeerContext {
    server: UdpSocket,
    key: [u8; 32],
    room_id: u64,
    room_key: u64,
    epoch: MediaEpoch,
    expected_idr: Vec<u8>,
    running: Arc<AtomicBool>,
    client_done: Arc<AtomicBool>,
    allow_video: Arc<AtomicBool>,
    peer_audio_received: Arc<AtomicBool>,
    sent_audio_packets: Arc<AtomicUsize>,
    blocked_video: Arc<Mutex<Vec<Vec<u8>>>>,
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn accept_relay_checkin(server: &UdpSocket, room_id: u64, room_key: u64) -> SocketAddr {
    let endpoint = server.local_addr().unwrap();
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
    src
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool, msg: &str) {
    let deadline = Instant::now() + timeout;
    while !pred() {
        assert!(Instant::now() < deadline, "{msg}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn wait_for_video_payload(
    server: &UdpSocket,
    peer_chan: &mut Live96,
    epoch: MediaEpoch,
    mut on_payload: impl FnMut(VideoChannelPayload<'_>) -> bool,
    msg: &str,
) {
    let mut buf = [0u8; 8198];
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let Ok((n, _)) = server.recv_from(&mut buf) else {
            continue;
        };
        let Ok(Some(opened)) = peer_chan.open(epoch, &buf[..n]) else {
            continue;
        };
        if (opened.packed_kind & 0xf0) != 0x20 {
            continue;
        }
        if let Ok(payload) = classify_video_channel_payload(opened.payload()) {
            if on_payload(payload) {
                return;
            }
        }
    }
    panic!("{msg}");
}

fn run_backpressure_peer(ctx: PeerContext) {
    let _stop_on_drop = StopOnDrop(ctx.running.clone());
    let client_addr = accept_relay_checkin(&ctx.server, ctx.room_id, ctx.room_key);
    ctx.server
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    let mut peer_chan = Live96::new(
        ctx.key,
        ctx.room_key,
        MediaContext {
            room_id: ctx.room_id,
            own_member: 7,
            peer_member: 3,
            connection_id: 1,
        },
        ctx.epoch,
    )
    .unwrap();
    peer_chan
        .authorize_transmit(
            ctx.epoch,
            TransmitScope::LegacyRelayAudio { key_generation: 1 },
        )
        .unwrap();
    peer_chan.set_prefer_live98_tx(true);

    let mut audio_enc = OpusEncoder::new(AudioFormat::new(16000, 1, 20).unwrap(), 20_000).unwrap();
    let encoded_silence = audio_enc.encode(&[0i16; 320]).unwrap();
    let peer_audio_conf = audio_packet::ordinary95_single(0, 0, 0, &encoded_silence).unwrap();
    let peer_audio_dg = peer_chan
        .seal_audio(ctx.epoch, 50, &peer_audio_conf)
        .unwrap();
    let nack = encode_video_nack(7, 3, 1, &[(1, 2)]);
    let nack_while_blocked = peer_chan.seal_video_nack(ctx.epoch, 50, 1, &nack).unwrap();
    let nack_after_send = peer_chan.seal_video_nack(ctx.epoch, 150, 1, &nack).unwrap();

    let mut buf = [0u8; 8198];
    let mut peer_received_audio = 0usize;
    wait_until(
        Duration::from_secs(2),
        || {
            if let Ok((n, _)) = ctx.server.recv_from(&mut buf) {
                if let Ok(Some(opened)) = peer_chan.open(ctx.epoch, &buf[..n]) {
                    if opened.packed_kind == 0x10 {
                        peer_received_audio += 1;
                    }
                }
            }
            ctx.blocked_video.lock().unwrap().len() >= 2
                && ctx.sent_audio_packets.load(Ordering::Acquire) >= 1
                && peer_received_audio >= 1
        },
        "expected blocked video attempts and live audio while video was blocked",
    );

    // NACK while video packet 1 is still blocked must not find it in video_arq_cache.
    ctx.server
        .send_to(&nack_while_blocked, client_addr)
        .unwrap();
    ctx.server.send_to(&peer_audio_dg, client_addr).unwrap();
    wait_until(
        Duration::from_secs(2),
        || ctx.peer_audio_received.load(Ordering::Acquire),
        "DirectLoop should process NACK and trailing peer audio barrier",
    );

    let blocked_snapshot = ctx.blocked_video.lock().unwrap().clone();
    assert!(blocked_snapshot.len() >= 2);
    assert!(
        blocked_snapshot.iter().all(|dg| dg == &blocked_snapshot[0]),
        "every retry must keep the exact sealed datagram and emit no ARQ response while blocked"
    );

    // Unblock video and verify the original datagram arrives and reassembles cleanly.
    ctx.allow_video.store(true, Ordering::Release);
    let mut reassembler = RsmVideoReassembler::new();
    wait_for_video_payload(
        &ctx.server,
        &mut peer_chan,
        ctx.epoch,
        |payload| {
            let VideoChannelPayload::RsmVideo(raw) = payload else {
                return false;
            };
            if let Ok(RsmIngestOutcome::Frame(frame)) = reassembler.ingest(raw) {
                assert!(frame.is_keyframe);
                assert_eq!(frame.payload, ctx.expected_idr);
                return true;
            }
            false
        },
        "peer should receive the retried video keyframe",
    );

    // Now that packet 1 was actually sent, a NACK must be answered from video_arq_cache.
    ctx.server.send_to(&nack_after_send, client_addr).unwrap();
    wait_for_video_payload(
        &ctx.server,
        &mut peer_chan,
        ctx.epoch,
        |payload| {
            let VideoChannelPayload::ArqResponse(raw) = payload else {
                return false;
            };
            assert_eq!(parse_rsm_packet_header(raw).unwrap().pkg_seq, Some(1));
            true
        },
        "peer NACK after send must be answered from video_arq_cache",
    );
    ctx.running.store(false, Ordering::Release);
    // Keep the peer UDP socket bound until DirectLoop exits so Windows does not
    // surface ICMP Port Unreachable (WSAECONNRESET) on any in-flight packet.
    let deadline = Instant::now() + Duration::from_secs(2);
    while !ctx.client_done.load(Ordering::Acquire) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
}

fn synthetic_h264_idr() -> Vec<u8> {
    let mut idr = Vec::new();
    idr.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x64, 0x00, 0x16, 0xac, 0xd2]);
    idr.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xee, 0x3c, 0x80]);
    idr.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88]);
    idr.extend((0..180u16).map(|i| (i & 0xff) as u8));
    idr
}

#[test]
fn direct_loop_retries_exact_video_datagram_keeps_audio_flowing_and_gates_arq_cache() {
    let key = [0x39u8; 32];
    let room_id = 91u64;
    let room_key = 109u64;
    let epoch = MediaEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
    };
    let h264_idr = synthetic_h264_idr();

    let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = server.local_addr().unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();

    let running = Arc::new(AtomicBool::new(true));
    let client_done = Arc::new(AtomicBool::new(false));
    let allow_video = Arc::new(AtomicBool::new(false));
    let peer_audio_received = Arc::new(AtomicBool::new(false));
    let sent_audio_packets = Arc::new(AtomicUsize::new(0));
    let blocked_video = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let sent_video = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));

    let peer_ctx = PeerContext {
        server,
        key,
        room_id,
        room_key,
        epoch,
        expected_idr: h264_idr.clone(),
        running: running.clone(),
        client_done: client_done.clone(),
        allow_video: allow_video.clone(),
        peer_audio_received: peer_audio_received.clone(),
        sent_audio_packets: sent_audio_packets.clone(),
        blocked_video: blocked_video.clone(),
    };
    let peer_thread = thread::spawn(move || run_backpressure_peer(peer_ctx));

    let (audio_tx, audio_rx) = mpsc::channel();
    for _ in 0..8 {
        audio_tx.send(DummyFrame(vec![1000i16; 320])).unwrap();
    }
    let (video_tx, video_rx) = mpsc::channel();
    video_tx
        .send(DirectVideoTx {
            generation: 1,
            codec: VideoWireCodec::H264,
            timestamp_ms: 100,
            fps: 15,
            kbps: 3500,
            annexb: h264_idr,
        })
        .unwrap();

    let host = BackpressureHost {
        running,
        allow_video,
        peer_audio_received,
        sent_audio_packets,
        blocked_video_datagrams: blocked_video.clone(),
        sent_video_datagrams: sent_video.clone(),
    };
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

    let result = run_direct_media_with_video(
        &host,
        DirectMediaOptions {
            epoch,
            peer_idle_timeout: Duration::from_secs(3),
        },
        media,
        audio_rx,
        Some(video_rx),
    );
    client_done.store(true, Ordering::Release);
    peer_thread.join().unwrap();
    result.unwrap();

    let blocked = blocked_video.lock().unwrap();
    let sent = sent_video.lock().unwrap();
    assert!(blocked.len() >= 2);
    assert!(sent.len() >= 2, "expected keyframe packet + ARQ response");
    assert_eq!(
        sent[0], blocked[0],
        "first delivered video datagram must be the exact retained blocked datagram"
    );
}

#[test]
fn direct_loop_desktop_rotate_param_sends_code_2_in_header_and_vf() {
    let key = [0x42u8; 32];
    let room_id = 92u64;
    let room_key = 110u64;
    let epoch = MediaEpoch {
        account_generation: 1,
        logout_epoch: 0,
        call_generation: 1,
        key_generation: 1,
    };
    let h264_idr = synthetic_h264_idr();

    let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = server.local_addr().unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();

    let running = Arc::new(AtomicBool::new(true));
    let client_done = Arc::new(AtomicBool::new(false));
    let peer_running = running.clone();
    let peer_client_done = client_done.clone();
    let expected_idr = h264_idr.clone();
    let peer_thread = thread::spawn(move || {
        let _stop_on_drop = StopOnDrop(peer_running.clone());
        let _client_addr = accept_relay_checkin(&server, room_id, room_key);
        server
            .set_read_timeout(Some(Duration::from_millis(20)))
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
        let mut reassembler = RsmVideoReassembler::new();
        let mut vf_orients = Vec::new();
        let mut media_orients = Vec::new();
        let mut saw_frame = false;
        wait_for_video_payload(
            &server,
            &mut peer_chan,
            epoch,
            |payload| {
                let VideoChannelPayload::RsmVideo(raw) = payload else {
                    return false;
                };
                let hdr = parse_rsm_packet_header(raw).unwrap();
                if hdr.is_virtual_frame {
                    assert_eq!(hdr.orientation, 5);
                    vf_orients.push(
                        hdr.virtual_frame_orientation
                            .expect("virtual frame must carry orientation"),
                    );
                } else {
                    media_orients.push(hdr.orientation);
                }
                if let Ok(RsmIngestOutcome::Frame(frame)) = reassembler.ingest(raw) {
                    assert!(frame.is_keyframe);
                    assert_eq!(frame.payload, expected_idr);
                    assert_eq!(frame.orientation, 2);
                    saw_frame = true;
                }
                saw_frame && !vf_orients.is_empty() && !media_orients.is_empty()
            },
            "peer should receive desktop upright video keyframe and virtual frame",
        );
        assert!(
            !vf_orients.is_empty() && vf_orients.iter().all(|&o| o == 2),
            "expected virtual-frame orientation 2, got {vf_orients:?}"
        );
        assert!(
            !media_orients.is_empty() && media_orients.iter().all(|&o| o == 2),
            "expected media-header orientation 2, got {media_orients:?}"
        );
        peer_running.store(false, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !peer_client_done.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
    });

    let (audio_tx, audio_rx) = mpsc::channel();
    for _ in 0..4 {
        audio_tx.send(DummyFrame(vec![1000i16; 320])).unwrap();
    }
    let (video_tx, video_rx) = mpsc::channel();
    video_tx
        .send(DirectVideoTx {
            generation: 1,
            codec: VideoWireCodec::H264,
            timestamp_ms: 100,
            fps: 15,
            kbps: 3500,
            annexb: h264_idr,
        })
        .unwrap();

    let host = BackpressureHost {
        running,
        allow_video: Arc::new(AtomicBool::new(true)),
        peer_audio_received: Arc::new(AtomicBool::new(false)),
        sent_audio_packets: Arc::new(AtomicUsize::new(0)),
        blocked_video_datagrams: Arc::new(Mutex::new(Vec::new())),
        sent_video_datagrams: Arc::new(Mutex::new(Vec::new())),
    };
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
        video_rotate_param: Some(1),
    };

    let result = run_direct_media_with_video(
        &host,
        DirectMediaOptions {
            epoch,
            peer_idle_timeout: Duration::from_secs(3),
        },
        media,
        audio_rx,
        Some(video_rx),
    );
    client_done.store(true, Ordering::Release);
    peer_thread.join().unwrap();
    result.unwrap();
}
