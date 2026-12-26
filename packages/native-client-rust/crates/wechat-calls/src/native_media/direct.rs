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
    session::{DirectVideoTxOrientation, NegotiatedMedia},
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
        parse_video_nack, VideoChannelPayload, VideoS2pCommand, P2S_MAX_SIZE_FORMAT_480,
        P2S_SCENE_FLOATING, P2S_SCENE_NORMAL,
    },
    video_qos::KeyframeRequestReason,
};
#[cfg(test)]
#[path = "direct_backpressure_tests.rs"]
mod backpressure_tests;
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
    channel.set_allow_legacy_wrap(host.allow_legacy_wrap());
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
        VideoStreamReceiver::new(connected_ms)
            .with_proactive_initial_requests(6)
            .with_max_size_formats(
                host.max_receive_video_size_format(),
                P2S_MAX_SIZE_FORMAT_480,
            )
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
        missing_audio_slots: 0,
        silence_half_slot: false,
        silence_active: false,
        rtp_sequence: 0,
        rtp_timestamp: 0,
        rx_order: RtpOrder::new(),
        rx_timeline: DirectRxAudioTimeline::new(),
        video_rx,
        video_tx: VideoTxPacer::with_orientation(
            selected.own_member,
            1,
            DirectVideoTxOrientation::from_rotate_param(media.video_rotate_param).wire_code(),
        ),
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
#[path = "direct_tests.rs"]
mod tests;
