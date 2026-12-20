//! Remote call video track state, JPEG decode mailbox, and compressed H.265/H.264 passthrough
//! receiver for CLI and desktop clients.

use super::compressed_rx;
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
};
use wechat_call_contracts::{
    call_types::{CallControl, CallEvent, CallTrack, CallTrackDirection, CallVideoCodec, CallView},
    pcm_envelope::{MediaPayloadKind, WireMediaFrame},
};

const MAX_DECODE_DIMENSION: u32 = 2048;
const MAX_DECODE_ALLOC_BYTES: u64 = 16 * 1024 * 1024;

/// Decoded RGB24 frame for clients that render raw pixels (such as the CLI).
#[derive(Clone, Debug)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Raw JPEG frame with display rotation metadata for zero-re-encode WebView rendering.
#[derive(Clone, Debug)]
pub struct RawVideoFrame {
    pub track_id: u32,
    pub generation: u32,
    pub participant_id: Option<String>,
    pub rotation_degrees: u16,
    pub jpeg: Vec<u8>,
}

struct DecodeJob {
    track_id: u32,
    generation: u32,
    rotation_degrees: u16,
    jpeg: Vec<u8>,
}

struct DecodeMailboxState {
    order: VecDeque<u32>,
    pending: BTreeMap<u32, DecodeJob>,
    closed: bool,
}

/// Per-track latest-frame mailbox: incoming JPEGs always overwrite any older
/// unstarted JPEG for the same track without dropping burst arrivals or starving
/// other conference participants.
pub struct DecodeMailbox {
    state: Mutex<DecodeMailboxState>,
    ready: Condvar,
}

impl Default for DecodeMailbox {
    fn default() -> Self {
        Self::new()
    }
}

impl DecodeMailbox {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(DecodeMailboxState {
                order: VecDeque::new(),
                pending: BTreeMap::new(),
                closed: false,
            }),
            ready: Condvar::new(),
        }
    }

    fn push(&self, job: DecodeJob) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        if guard.closed {
            return false;
        }
        let track_id = job.track_id;
        if guard.pending.insert(track_id, job).is_none() {
            guard.order.push_back(track_id);
        }
        self.ready.notify_one();
        true
    }

    fn pop_blocking(&self) -> Option<DecodeJob> {
        let mut guard = self.state.lock().ok()?;
        loop {
            if let Some(track_id) = guard.order.pop_front() {
                if let Some(job) = guard.pending.remove(&track_id) {
                    return Some(job);
                }
            }
            if guard.closed {
                return None;
            }
            guard = self.ready.wait(guard).ok()?;
        }
    }

    pub fn close(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.closed = true;
            guard.pending.clear();
            guard.order.clear();
        }
        self.ready.notify_all();
    }
}

struct DecodedJob {
    track_id: u32,
    generation: u32,
    frame: DecodedFrame,
}

/// Active remote video stream metadata and latest decoded frame (when RGB decoding is enabled).
pub struct RemoteVideoTrack {
    pub track: CallTrack,
    pub label: String,
    pub active: bool,
    pub frame: Option<DecodedFrame>,
    pub frames_received: u64,
}

fn clean_peer_label(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect()
}

/// Tracks active remote video streams with generation and retirement fencing.
///
/// Construct with [`ReceiveVideo::new`] to decode incoming JPEGs into rotated
/// RGB24 frames on a background thread (for terminal rendering), or
/// [`ReceiveVideo::new_passthrough`] to forward validated raw JPEG frames and
/// rotation degrees straight to a WebView without CPU decoding.
pub struct ReceiveVideo {
    tracks: BTreeMap<u32, RemoteVideoTrack>,
    retired: BTreeMap<u32, u32>,
    peer_label: Option<String>,
    peer_camera_off: bool,
    decode_rgb: bool,
    mailbox: Arc<DecodeMailbox>,
    decoded_latest: Option<Arc<Mutex<BTreeMap<u32, DecodedJob>>>>,
    decoder: Option<JoinHandle<()>>,
    raw_pending: BTreeMap<u32, RawVideoFrame>,
    raw_order: VecDeque<u32>,
    compressed_rx: compressed_rx::CompressedRxPool,
}

impl ReceiveVideo {
    pub fn new(tracks: Vec<CallTrack>) -> Self {
        let mailbox = Arc::new(DecodeMailbox::new());
        let worker_mailbox = mailbox.clone();
        let decoded_latest = Arc::new(Mutex::new(BTreeMap::<u32, DecodedJob>::new()));
        let worker_decoded = decoded_latest.clone();
        let decoder = thread::Builder::new()
            .name("wx-call-video-dec".into())
            .spawn(move || {
                while let Some(job) = worker_mailbox.pop_blocking() {
                    let mut reader = image::ImageReader::with_format(
                        std::io::Cursor::new(&job.jpeg),
                        image::ImageFormat::Jpeg,
                    );
                    let mut limits = image::Limits::default();
                    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
                    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
                    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
                    reader.limits(limits);
                    let img = match reader.decode() {
                        Ok(img) => img,
                        Err(error) => {
                            crate::transport::debug_call(
                                "video",
                                format_args!(
                                    "dropped undecodable JPEG track={} bytes={}: {error}",
                                    job.track_id,
                                    job.jpeg.len()
                                ),
                            );
                            continue;
                        }
                    };
                    let img = match job.rotation_degrees {
                        90 => img.rotate90(),
                        180 => img.rotate180(),
                        270 => img.rotate270(),
                        _ => img,
                    };
                    let rgb = img.to_rgb8();
                    let (width, height) = rgb.dimensions();
                    if width == 0 || height == 0 {
                        continue;
                    }
                    if let Ok(mut guard) = worker_decoded.lock() {
                        guard.insert(
                            job.track_id,
                            DecodedJob {
                                track_id: job.track_id,
                                generation: job.generation,
                                frame: DecodedFrame {
                                    width,
                                    height,
                                    rgb: rgb.into_raw(),
                                },
                            },
                        );
                    }
                }
            })
            .ok();
        let mut value = Self {
            tracks: BTreeMap::new(),
            retired: BTreeMap::new(),
            peer_label: None,
            peer_camera_off: false,
            decode_rgb: true,
            mailbox,
            decoded_latest: Some(decoded_latest),
            decoder,
            raw_pending: BTreeMap::new(),
            raw_order: VecDeque::new(),
            compressed_rx: compressed_rx::CompressedRxPool::new(None),
        };
        for track in tracks {
            if track.is_video() && track.direction() == CallTrackDirection::Receive {
                value.upsert_track(track);
            }
        }
        value
    }

    pub fn new_passthrough(tracks: Vec<CallTrack>) -> Self {
        Self::new_passthrough_with_ffmpeg(tracks, None)
    }

    /// Construct a passthrough receiver that forwards raw JPEGs directly and decodes incoming
    /// compressed H.265/H.264 Annex-B tracks locally via FFmpeg into full-resolution JPEGs.
    pub fn new_passthrough_with_ffmpeg(tracks: Vec<CallTrack>, ffmpeg: Option<PathBuf>) -> Self {
        let mut value = Self {
            tracks: BTreeMap::new(),
            retired: BTreeMap::new(),
            peer_label: None,
            peer_camera_off: false,
            decode_rgb: false,
            mailbox: Arc::new(DecodeMailbox::new()),
            decoded_latest: None,
            decoder: None,
            raw_pending: BTreeMap::new(),
            raw_order: VecDeque::new(),
            compressed_rx: compressed_rx::CompressedRxPool::new(ffmpeg),
        };
        for track in tracks {
            if track.is_video() && track.direction() == CallTrackDirection::Receive {
                value.upsert_track(track);
            }
        }
        value
    }

    pub fn upsert_track(&mut self, track: CallTrack) {
        if !track.is_video() || track.direction() != CallTrackDirection::Receive {
            return;
        }
        let track_id = track.id();
        let generation = track.generation();
        if self
            .retired
            .get(&track_id)
            .is_some_and(|old| generation <= *old)
        {
            return;
        }
        let active = match &track {
            CallTrack::Video { active, .. } => *active,
            CallTrack::Audio { .. } => false,
        };
        if let Some(existing) = self.tracks.get_mut(&track_id) {
            if generation < existing.track.generation() {
                return;
            }
            if generation > existing.track.generation() {
                existing.frame = None;
                self.raw_pending.remove(&track_id);
                self.raw_order.retain(|id| *id != track_id);
                self.compressed_rx.remove_track(track_id);
            }
            existing.track = track;
            existing.active = active;
            return;
        }
        let label = track
            .participant_id()
            .map(|id| clean_peer_label(id, 32))
            .or_else(|| self.peer_label.clone())
            .unwrap_or_else(|| "Peer".into());
        self.tracks.insert(
            track_id,
            RemoteVideoTrack {
                track,
                label,
                active,
                frame: None,
                frames_received: 0,
            },
        );
    }

    pub fn event(&mut self, event: &CallEvent, call_id: &str) -> bool {
        match event {
            CallEvent::TrackAdded { call_id: id, track }
            | CallEvent::TrackUpdated { call_id: id, track }
                if id == call_id
                    && track.is_video()
                    && track.direction() == CallTrackDirection::Receive =>
            {
                self.upsert_track(track.clone());
                true
            }
            CallEvent::TrackRemoved {
                call_id: id,
                track_id,
                generation,
                ..
            } if id == call_id => {
                if self.retired.len() < 256 || self.retired.contains_key(track_id) {
                    self.retired
                        .entry(*track_id)
                        .and_modify(|old| *old = (*old).max(*generation))
                        .or_insert(*generation);
                }
                if self
                    .tracks
                    .get(track_id)
                    .is_some_and(|entry| entry.track.generation() <= *generation)
                {
                    self.tracks.remove(track_id);
                    self.raw_pending.remove(track_id);
                    self.raw_order.retain(|id| id != track_id);
                    self.compressed_rx.remove_track(*track_id);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    pub fn roster(&mut self, call: &CallView) {
        if let Some(control) = call.controls.iter().find_map(|entry| match entry.control {
            CallControl::Camera { enabled } => Some((&entry.participant_id, enabled)),
            _ => None,
        }) {
            self.peer_label = Some(clean_peer_label(control.0, 32));
            self.peer_camera_off = !control.1;
        } else if let Some(first) = call.controls.first() {
            self.peer_label = Some(clean_peer_label(&first.participant_id, 32));
        }

        for entry in self.tracks.values_mut() {
            if let Some(pid) = entry.track.participant_id() {
                if let Some(participant) =
                    call.participants.iter().find(|p| p.participant_id == pid)
                {
                    entry.label = clean_peer_label(&participant.contact_id, 32);
                    if let Some(cam) = participant.camera_enabled {
                        entry.active = cam;
                    }
                }
            } else if let Some(peer) = &self.peer_label {
                entry.label = peer.clone();
            }
        }
    }

    pub fn set_peer_label(&mut self, label: &str) {
        let cleaned = clean_peer_label(label, 32);
        if cleaned.is_empty() {
            return;
        }
        self.peer_label = Some(cleaned.clone());
        for entry in self.tracks.values_mut() {
            if entry.track.participant_id().is_none() {
                entry.label = cleaned.clone();
            }
        }
    }

    /// Non-blocking handoff of an incoming JPEG or compressed H.265/H.264 video frame.
    pub fn binary_frame(&mut self, wire: &WireMediaFrame<'_>) -> bool {
        let compressed_codec = match wire.kind {
            MediaPayloadKind::Jpeg => None,
            MediaPayloadKind::H265AnnexB if !self.decode_rgb => Some(CallVideoCodec::H265),
            MediaPayloadKind::H264AnnexB if !self.decode_rgb => Some(CallVideoCodec::H264),
            _ => return false,
        };
        let track_id = wire.header.track_id;
        let generation = wire.header.generation;
        if self
            .retired
            .get(&track_id)
            .is_some_and(|old| generation <= *old)
        {
            return false;
        }
        let Some(entry) = self.tracks.get_mut(&track_id) else {
            return false;
        };
        if generation != entry.track.generation() {
            return false;
        }
        if let Some(codec) = compressed_codec {
            if !self.compressed_rx.push_frame(
                track_id,
                generation,
                codec,
                wire.flags,
                wire.rotation_degrees(),
                wire.payload(),
            ) {
                return false;
            }
            self.collect_compressed_decoded();
            return true;
        }
        self.compressed_rx.remove_track(track_id);
        if self.decode_rgb {
            return self.mailbox.push(DecodeJob {
                track_id,
                generation,
                rotation_degrees: wire.rotation_degrees(),
                jpeg: wire.payload().to_vec(),
            });
        }
        entry.active = true;
        entry.frames_received = entry.frames_received.saturating_add(1);
        let participant_id = entry.track.participant_id().map(str::to_owned);
        if participant_id.is_none() {
            self.peer_camera_off = false;
        }
        let frame = RawVideoFrame {
            track_id,
            generation,
            participant_id,
            rotation_degrees: wire.rotation_degrees(),
            jpeg: wire.payload().to_vec(),
        };
        if self.raw_pending.insert(track_id, frame).is_none() {
            self.raw_order.push_back(track_id);
        }
        true
    }

    fn collect_compressed_decoded(&mut self) {
        for done in self.compressed_rx.poll_ready() {
            if self
                .retired
                .get(&done.track_id)
                .is_some_and(|old| done.generation <= *old)
            {
                continue;
            }
            let Some(entry) = self.tracks.get_mut(&done.track_id) else {
                continue;
            };
            if done.generation != entry.track.generation() {
                continue;
            }
            entry.active = true;
            entry.frames_received = entry.frames_received.saturating_add(1);
            let participant_id = entry.track.participant_id().map(str::to_owned);
            if participant_id.is_none() {
                self.peer_camera_off = false;
            }
            let frame = RawVideoFrame {
                track_id: done.track_id,
                generation: done.generation,
                participant_id,
                rotation_degrees: done.rotation_degrees,
                jpeg: done.jpeg,
            };
            if self.raw_pending.insert(done.track_id, frame).is_none() {
                self.raw_order.push_back(done.track_id);
            }
        }
    }

    /// Drain receive track IDs whose local compressed decoder needs a fresh keyframe.
    pub fn take_keyframe_requests(&mut self) -> Vec<u32> {
        self.compressed_rx.take_keyframe_requests()
    }

    /// Drain frames completed by the background JPEG decoder (RGB mode).
    pub fn poll_decoded(&mut self) -> bool {
        !self.poll_decoded_ids().is_empty()
    }

    /// Drain frames completed by the background JPEG decoder and return the track
    /// IDs that received a newly decoded frame.
    pub fn poll_decoded_ids(&mut self) -> Vec<u32> {
        let Some(latest) = &self.decoded_latest else {
            return Vec::new();
        };
        let pending = match latest.lock() {
            Ok(mut guard) => std::mem::take(&mut *guard),
            Err(_) => return Vec::new(),
        };
        let mut updated = Vec::new();
        for (_, done) in pending {
            if self
                .retired
                .get(&done.track_id)
                .is_some_and(|old| done.generation <= *old)
            {
                continue;
            }
            let Some(entry) = self.tracks.get_mut(&done.track_id) else {
                continue;
            };
            if done.generation != entry.track.generation() {
                continue;
            }
            entry.frame = Some(done.frame);
            entry.active = true;
            entry.frames_received = entry.frames_received.saturating_add(1);
            if entry.track.participant_id().is_none() {
                self.peer_camera_off = false;
            }
            updated.push(done.track_id);
        }
        updated
    }

    /// Drain pending latest-per-track raw JPEG frames (passthrough mode, including
    /// locally decoded compressed H.265/H.264 frames).
    pub fn drain_raw_frames(&mut self) -> Vec<RawVideoFrame> {
        self.collect_compressed_decoded();
        let mut frames = Vec::with_capacity(self.raw_pending.len());
        while let Some(track_id) = self.raw_order.pop_front() {
            if let Some(frame) = self.raw_pending.remove(&track_id) {
                frames.push(frame);
            }
        }
        frames
    }

    pub fn tracks(&self) -> &BTreeMap<u32, RemoteVideoTrack> {
        &self.tracks
    }

    pub fn peer_camera_off(&self) -> bool {
        self.peer_camera_off
    }

    pub fn has_visible_video(&self) -> bool {
        !self.tracks.is_empty()
    }

    pub fn active_track_count(&self) -> usize {
        self.tracks.values().filter(|entry| entry.active).count()
    }
}

impl Drop for ReceiveVideo {
    fn drop(&mut self) {
        self.mailbox.close();
        if let Some(handle) = self.decoder.take() {
            let _ = handle.join();
        }
    }
}
