//! Direct voice and video transport, codec state, packet ordering and pacing.
use super::{
    connect_relay_with_early, rx_trace::RxTrace, DirectAudioFrame, DirectMediaHost,
    DirectMediaOptions, DirectVideoTx, MediaMetric, PreconnectedRelay, TxAudioJitterBuffer,
};
use crate::{
    audio::{AudioDecoder, AudioEncoder, AudioFormat},
    opus::{OpusDecoder, OpusEncoder},
    ordering::RtpOrder,
    playout::FramePacer,
    session::NegotiatedMedia,
    video_stream::{VideoStreamReceiver, VideoTxPacer, VideoTxSendAction},
};
use anyhow::{bail, ensure, Result};
use std::{
    collections::VecDeque,
    net::UdpSocket,
    sync::mpsc::Receiver,
    thread,
    time::{Duration, Instant},
};
use wechat_protocol::calls::{
    audio_packet::{self, Live96, MediaContext, TransmitScope},
    relay::{RelayEpoch, SelectedRelay},
    rudp::{self, RudpAckTracker},
    video_arq::VideoArqSendCache,
    video_packet::{
        classify_video_channel_payload, encode_p2s_report_in_scene, encode_video_nack, parse_s2p,
        parse_video_nack, VideoChannelPayload, VideoS2pCommand, P2S_CODEC_SUPPORT_H264_H265,
        P2S_SCENE_FLOATING, P2S_SCENE_NORMAL,
    },
    video_qos::KeyframeRequestReason,
};
#[path = "direct_loop.rs"]
mod media_loop;
#[path = "direct_video_trace.rs"]
mod video_trace;

pub fn run_direct_media<H: DirectMediaHost>(
    host: &H,
    options: DirectMediaOptions,
    media: NegotiatedMedia,
    audio: Receiver<H::Frame>,
) -> Result<()> {
    run_direct_media_with_video(host, options, media, audio, None)
}

/// Run direct voice + optional video transport over the negotiated UDP relay.
pub fn run_direct_media_with_video<H: DirectMediaHost>(
    host: &H,
    options: DirectMediaOptions,
    media: NegotiatedMedia,
    audio: Receiver<H::Frame>,
    video: Option<Receiver<DirectVideoTx>>,
) -> Result<()> {
    run_direct_media_with_preconnected_relay(host, options, media, audio, video, None)
}

/// Run direct voice + optional video transport, reusing a ringing [`PreconnectedRelay`]
/// when its room/member/connection/endpoint matches the admitted `Join` relay.
pub fn run_direct_media_with_preconnected_relay<H: DirectMediaHost>(
    host: &H,
    options: DirectMediaOptions,
    media: NegotiatedMedia,
    audio: Receiver<H::Frame>,
    video: Option<Receiver<DirectVideoTx>>,
    preconnected: Option<PreconnectedRelay>,
) -> Result<()> {
    let started = Instant::now();
    ensure!(
        matches!(media.frames_per_packet, 1 | 2),
        "Unsupported call packet grouping"
    );
    let clock = || elapsed_ms(started);
    let epoch = options.epoch;
    let relay_epoch = RelayEpoch {
        account_generation: epoch.account_generation,
        logout_epoch: epoch.logout_epoch,
        call_generation: epoch.call_generation,
        key_generation: epoch.key_generation,
        socket_generation: 1,
        attempt_id: 1,
    };
    let selected = media.relay;
    let endpoint = selected.endpoint;
    let video_trace = std::env::var("WX_CALL_VIDEO_TRACE").as_deref() == Ok("1");
    let (socket, early_packets) = open_direct_relay(
        host,
        &selected,
        relay_epoch,
        started,
        preconnected,
        video_trace,
    )?;
    let mut channel = Live96::new(
        *selected.media_key,
        selected.room_key,
        MediaContext {
            room_id: selected.room_id,
            own_member: selected.own_member,
            peer_member: media.peer_member,
            connection_id: selected.connection_id,
        },
        epoch,
    )?;
    channel.authorize_transmit(
        epoch,
        TransmitScope::LegacyRelayAudio {
            key_generation: epoch.key_generation,
        },
    )?;
    channel.set_prefer_live98_tx(host.prefer_live98_tx());
    let mut relay_qos = Live96::new_relay_qos(
        *selected.media_key,
        selected.room_key,
        selected.room_id,
        selected.own_member,
        selected.connection_id,
        epoch,
    )?;
    let format = AudioFormat::new(16000, 1, 20)?;
    let decoder = OpusDecoder::new(format)?;
    let encoder = OpusEncoder::new(format, 20_000)?;
    ensure!(host.current(), "Call stopped before transport admission");
    // Current joined peer AV + selected codec were admitted by take_media;
    // Ready establishes this transport. Peer speech is not a prerequisite for
    // transmitting; actual decoded/heard audio remains a separate observation.
    host.connected()?;
    let probe = channel.seal_probe_init(epoch, clock())?;
    if !host.submit(&socket, endpoint, &probe, &[])? {
        if !host.current() {
            relay_qos.close();
            channel.close();
            return Ok(());
        }
        bail!("Call stopped during initial probe");
    }
    let encoder_generation = host.generation();
    let pacer = FramePacer::new(format, started.elapsed());
    let connected_ms = clock();
    let video_enabled = media.video_enabled || video.is_some();
    let video_rx = if video_enabled {
        VideoStreamReceiver::new(connected_ms).with_proactive_initial_requests(6)
    } else {
        VideoStreamReceiver::new(connected_ms)
    };
    let mut state = media_loop::DirectLoop {
        host,
        socket: &socket,
        audio: &audio,
        video: video.as_ref(),
        endpoint,
        epoch,
        started,
        peer_idle_timeout: options.peer_idle_timeout,
        own_member: selected.own_member,
        connection_id: selected.connection_id,
        peer_member: media.peer_member,
        frames_per_packet: media.frames_per_packet,
        video_enc_mask: media.video_enc_mask,
        video_enabled,
        video_trace,
        early_packets,
        buffer: [0u8; 8198],
        channel,
        relay_qos,
        decoder,
        encoder,
        encoder_generation,
        pacer,
        tx_audio_buf: TxAudioJitterBuffer::<H::Frame>::new(),
        pending: None,
        pending_gap_slots: 0,
        rtp_sequence: 0,
        rtp_timestamp: 0,
        rx_order: RtpOrder::new(),
        rx_timeline: DirectRxAudioTimeline::new(),
        video_rx,
        video_tx: VideoTxPacer::new(selected.own_member, 1),
        video_arq_cache: VideoArqSendCache::new(),
        last_p2s_tx: None,
        p2s_live: false,
        p2s_seq: 1,
        last_peer_activity: Instant::now(),
        trace: video_trace::DirectVideoTrace::new(Instant::now()),
        rx_trace: RxTrace::from_env(),
        rudp_acks: RudpAckTracker::default(),
    };
    let media_result = state.run();
    state.rx_trace.finish(media_result.as_ref().err());
    state.relay_qos.close();
    state.channel.close();
    media_result
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Reuse the ringing pre-connected relay when it matches the admitted relay and
/// is fresh enough; otherwise check in again.
fn open_direct_relay<H: DirectMediaHost>(
    host: &H,
    selected: &SelectedRelay,
    relay_epoch: RelayEpoch,
    started: Instant,
    preconnected: Option<PreconnectedRelay>,
    video_trace: bool,
) -> Result<(UdpSocket, VecDeque<Vec<u8>>)> {
    Ok(match preconnected {
        Some(mut ready) if ready.matches(selected) && ready.age() <= MAX_PRECONNECTED_RELAY_AGE => {
            ready.drain_early_packets();
            if video_trace {
                eprintln!(
                    "[wechat-call-video] direct relay reused preconnected endpoint={} conn={} age_ms={} early_pkts={}",
                    selected.endpoint,
                    selected.connection_id,
                    ready.age().as_millis(),
                    ready.early_packet_count()
                );
            }
            ready.into_parts()
        }
        _ => {
            let (sock, early) = connect_relay_with_early(
                selected,
                relay_epoch,
                started,
                || host.current(),
                |socket, endpoint, packet| {
                    ensure!(
                        host.submit(socket, endpoint, packet, &[])?,
                        "Call relay handoff stopped"
                    );
                    Ok(())
                },
            )?;
            if video_trace {
                eprintln!(
                    "[wechat-call-video] direct relay connected fresh endpoint={} conn={} elapsed_ms={} early_pkts={}",
                    selected.endpoint,
                    selected.connection_id,
                    started.elapsed().as_millis(),
                    early.len()
                );
            }
            (sock, early)
        }
    })
}

/// Maximum age of a ringing pre-connected UDP relay socket before post-`Join`
/// media startup falls back to a fresh check-in (avoids reusing stale NAT/relay
/// bindings after long ringing).
const MAX_PRECONNECTED_RELAY_AGE: Duration = Duration::from_secs(20);

fn synchronize_encoder_generation<T>(
    encoder: &mut impl AudioEncoder,
    current: &mut u32,
    pending: &mut Option<T>,
    next: u32,
) -> Result<()> {
    if *current != next {
        *pending = None;
        encoder.reset()?;
        *current = next;
    }
    Ok(())
}

/// Aligns inbound direct-call Opus primaries onto a monotonic 16 kHz
/// sample-offset timeline (320-sample / 20 ms slots) using RTP sequence gaps
/// and wall-clock DTX re-anchoring, independent of the sender's RTP clock rate.
struct DirectRxAudioTimeline {
    last_offset: Option<u64>,
    last_rx_at: Option<Instant>,
}

impl DirectRxAudioTimeline {
    fn new() -> Self {
        Self {
            last_offset: None,
            last_rx_at: None,
        }
    }

    fn admit_offsets(
        &mut self,
        primary_count: usize,
        skip: usize,
        gap: u16,
        elapsed_ms: u64,
        now: Instant,
    ) -> Vec<u64> {
        let emitted = primary_count.saturating_sub(skip);
        if emitted == 0 {
            return Vec::new();
        }
        let wall_offset = (elapsed_ms / 20).saturating_mul(320);
        let first_wall = wall_offset.saturating_sub(((emitted - 1) as u64).saturating_mul(320));
        let inter_arrival_gap = self
            .last_rx_at
            .is_some_and(|prev| now.saturating_duration_since(prev) > Duration::from_millis(120));

        let mut next_offset = match self.last_offset {
            None => first_wall,
            Some(last) => {
                let min_next = last.saturating_add(320);
                if inter_arrival_gap {
                    // Sender paused (DTX silence) or stalled: re-anchor monotonically
                    // to wall time so resumed speech starts on time without building lag.
                    first_wall.max(min_next)
                } else {
                    // Advance by exact sequence gap (bounded so a sequence jump never
                    // pushes the presentation clock far past wall time).
                    let bounded_gap = u64::from(gap).min(25);
                    min_next.saturating_add(bounded_gap.saturating_mul(320))
                }
            }
        };

        let mut out = Vec::with_capacity(emitted);
        for _ in 0..emitted {
            out.push(next_offset);
            self.last_offset = Some(next_offset);
            next_offset = next_offset.saturating_add(320);
        }
        self.last_rx_at = Some(now);
        out
    }
}

#[cfg(test)]
mod tests {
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
                    p::message(&[p::bytes(1, &public), p::uint(2, room_id), p::uint(3, 10)])
                        .unwrap();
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
                    p::message(&[p::bytes(1, &public), p::uint(2, room_id), p::uint(3, 10)])
                        .unwrap();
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
                    p::message(&[p::bytes(1, &public), p::uint(2, room_id), p::uint(3, 10)])
                        .unwrap();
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
                    p::message(&[p::bytes(1, &public), p::uint(2, room_id), p::uint(3, 10)])
                        .unwrap();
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
}
