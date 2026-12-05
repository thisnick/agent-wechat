//! Conference receive tracks, one paced uplink and optional generated diagnostics.
use super::{
    connect_relay_with_early, reconcile_roster, BoundConferenceReceiver, DirectAudioFrame,
    DirectMediaHost, DirectVideoTx, MediaMetric, TxAudioJitterBuffer,
};
use crate::{
    conference_media::{ConferenceReceiver as Receiver, DecodedAudio, StreamReport},
    conference_send::ConferenceSender,
    session::ConferenceMember,
    video_stream::{VideoTxPacer, VideoTxSendAction},
};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use wechat_protocol::calls::{
    audio_packet::{self, Live96, MediaEpoch},
    relay::{RelayEpoch, SelectedRelay},
    rudp,
    video_packet::{
        annexb_nalu_types, encode_p2s_report, encode_video_nack, parse_s2p, VideoS2pCommand,
        P2S_CODEC_SUPPORT_H264_H265,
    },
    video_qos::KeyframeRequestReason,
};
#[path = "conference_p2s.rs"]
mod p2s;
#[path = "conference_loop.rs"]
mod run_loop;
#[path = "conference_tone.rs"]
mod tone;
use p2s::UnsentFreezes;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConferenceMediaReport {
    pub relay_ready: bool,
    pub datagrams: u64,
    pub unselected_source: u64,
    pub unselected_member: u64,
    pub unsupported_envelopes: BTreeMap<u8, u64>,
    pub streams: BTreeMap<u16, StreamReport>,
    pub failure: Option<&'static str>,
    pub control_stopped: bool,
    pub control_failure: Option<&'static str>,
    pub transmits_audio: bool,
    pub sends_control_replies: bool,
    pub ignored_controls: u64,
    pub unattributed: BTreeMap<u16, StreamReport>,
    pub roster_updates: u64,
    pub peak_joined_remote_members: usize,
    pub observation_started_at_ms: Option<u64>,
    pub two_remote_members_observed: bool,
    pub max_sources_in_one_second: usize,
    pub overlapping_signal_second_bins: usize,
    pub second_speaker_wait_expired: bool,
    pub all_remotes_left: bool,
    pub transmit: tone::ToneReport,
}

pub struct ConferenceRoster {
    pub revision: u64,
    pub members: Vec<ConferenceMember>,
}

#[derive(Clone, Copy)]
pub struct ConferenceMediaOptions {
    pub epoch: MediaEpoch,
    pub multi_speaker: bool,
    pub transmit_grouping: Option<u8>,
    pub video_enabled: bool,
}

pub struct ConferenceReceiveTrack {
    pub member: u16,
    pub generation: u32,
}

pub trait ConferenceMediaHost: DirectMediaHost {
    fn receive_tracks(&self, tracks: Vec<ConferenceReceiveTrack>) -> Result<()>;
    fn receive_track_pcm(&self, member: u16, generation: u32, frame: DecodedAudio) -> Result<()>;
    fn submit_generation(
        &self,
        socket: &UdpSocket,
        endpoint: SocketAddr,
        packet: &[u8],
        frames: &[&Self::Frame],
        generation: u32,
    ) -> Result<bool>;
}

pub fn run_conference_media<H: ConferenceMediaHost>(
    host: &H,
    selected: SelectedRelay,
    roster: &Mutex<ConferenceRoster>,
    stop: &AtomicBool,
    options: ConferenceMediaOptions,
    audio: Option<std::sync::mpsc::Receiver<H::Frame>>,
) -> ConferenceMediaReport {
    run_conference_media_with_video(host, selected, roster, stop, options, audio, None)
}

/// Run conference audio + optional video media transport over the negotiated relay.
pub fn run_conference_media_with_video<H: ConferenceMediaHost>(
    host: &H,
    selected: SelectedRelay,
    roster: &Mutex<ConferenceRoster>,
    stop: &AtomicBool,
    options: ConferenceMediaOptions,
    audio: Option<std::sync::mpsc::Receiver<H::Frame>>,
    video: Option<std::sync::mpsc::Receiver<DirectVideoTx>>,
) -> ConferenceMediaReport {
    let report = ConferenceMediaReport::default();
    let started = Instant::now();
    let epoch = options.epoch;
    let relay_epoch = RelayEpoch {
        account_generation: epoch.account_generation,
        logout_epoch: epoch.logout_epoch,
        call_generation: epoch.call_generation,
        key_generation: epoch.key_generation,
        socket_generation: 1,
        attempt_id: 1,
    };
    let output_generation = host.generation();
    let video_enabled = options.video_enabled || video.is_some();
    let video_trace = std::env::var("WX_CALL_VIDEO_TRACE").as_deref() == Ok("1");
    let mut state = run_loop::ConferenceLoop {
        host,
        selected: &selected,
        roster,
        stop,
        options,
        audio: audio.as_ref(),
        video: video.as_ref(),
        report,
        started,
        epoch,
        stage: "relay_setup_failed",
        sender: None,
        app_sender: None,
        tx_audio_buf: TxAudioJitterBuffer::<H::Frame>::new(),
        source_permits: Vec::<H::Frame>::new(),
        output_generation,
        seen_remote: false,
        receivers: BTreeMap::<u16, BoundConferenceReceiver>::new(),
        unattributed: BTreeMap::<u16, Receiver>::new(),
        last_p2s_tx: None,
        p2s_seq: 1,
        unsent_freezes: UnsentFreezes::default(),
        video_enabled,
        video_trace,
        trace: run_loop::ConferenceVideoTrace::new(Instant::now()),
    };
    let result = state.run(relay_epoch);
    let run_loop::ConferenceLoop {
        mut report,
        stage,
        sender,
        receivers,
        unattributed,
        ..
    } = state;
    if result.is_err() {
        report.failure = Some(stage);
    }
    let mut signal_sources = BTreeMap::<u16, usize>::new();
    for (member, mut bound) in receivers {
        bound.receiver.close();
        for (bin, frames) in &bound.receiver.report.nonzero_second_bins {
            if *frames > 0 {
                *signal_sources.entry(*bin).or_default() += 1;
            }
        }
        report
            .streams
            .insert(member, std::mem::take(&mut bound.receiver.report));
    }
    for (member, mut receiver) in unattributed {
        receiver.close();
        report
            .unattributed
            .insert(member, std::mem::take(&mut receiver.report));
    }
    if let Some(tone) = sender {
        report.transmit = tone.finish();
    }
    report.transmits_audio = report.transmit.submitted_datagrams > 0;
    report.max_sources_in_one_second = signal_sources.values().copied().max().unwrap_or(0);
    report.overlapping_signal_second_bins =
        signal_sources.values().filter(|count| **count >= 2).count();
    report
}
