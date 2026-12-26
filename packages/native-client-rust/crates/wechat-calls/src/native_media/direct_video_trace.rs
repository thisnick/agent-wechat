//! Counters and log lines behind the opt-in `WX_CALL_VIDEO_TRACE=1` output of a
//! direct call.
use super::*;
use wechat_protocol::calls::{
    audio_packet::OpenedPayload,
    video_packet::{ReassembledVideoFrame, RsmPacketHeader, VideoWireCodec},
};

/// Counters behind the opt-in `WX_CALL_VIDEO_TRACE=1` lines of a direct call.
pub(super) struct DirectVideoTrace {
    pub(super) arq_tx: u64,
    pub(super) last: Instant,
    pub(super) rx_pkts: u64,
    pub(super) frames_ok: u64,
    pub(super) fec_ok: u64,
    pub(super) drops: u64,
    pub(super) last_orient: u8,
    vf_logged: bool,
    kf_logged: u32,
    iframe_frames_logged: u32,
    last_iframe_fidx: Option<u32>,
    fec_logged: u32,
    drop_logged: u32,
    pub(super) ingest_err_logged: u32,
    pub(super) last_s2p: Option<VideoS2pCommand>,
    pub(super) nack_tx_logged: u32,
    pub(super) rx_rtcp_logged: u32,
    pub(super) rx_video_wire_logged: bool,
    pub(super) tx_ireq_wire_logged: u32,
}

impl DirectVideoTrace {
    pub(super) fn new(last: Instant) -> Self {
        Self {
            arq_tx: 0,
            last,
            rx_pkts: 0,
            frames_ok: 0,
            fec_ok: 0,
            drops: 0,
            last_orient: 0,
            vf_logged: false,
            kf_logged: 0,
            iframe_frames_logged: 0,
            last_iframe_fidx: None,
            fec_logged: 0,
            drop_logged: 0,
            ingest_err_logged: 0,
            last_s2p: None,
            nack_tx_logged: 0,
            rx_rtcp_logged: 0,
            rx_video_wire_logged: false,
            tx_ireq_wire_logged: 0,
        }
    }

    pub(super) fn rsm_header(
        &mut self,
        video_trace: bool,
        opened: &OpenedPayload,
        channel_stream_id: u8,
        raw: &[u8],
        hdr: &RsmPacketHeader,
    ) {
        if video_trace && !self.vf_logged && hdr.is_virtual_frame {
            self.vf_logged = true;
            eprintln!(
                "[wechat-call-video] rx vf ext_byte={} stream={} hdr={:02x?}",
                opened.extension_byte(),
                channel_stream_id,
                &raw[..raw.len().min(32)]
            );
        }
        if video_trace
            && self.iframe_frames_logged < 32
            && hdr.is_iframe
            && self.last_iframe_fidx != Some(hdr.frame_index)
        {
            self.last_iframe_fidx = Some(hdr.frame_index);
            self.iframe_frames_logged += 1;
            eprintln!(
                "[wechat-call-video] rx iframe_frame #{} fidx={} stream={} s={} r={} x={} g={} pkg={} f={}/{} fc={} ext_len={} bytes={} hdr={:02x?}",
                self.iframe_frames_logged,
                hdr.frame_index,
                channel_stream_id,
                hdr.s_per_group,
                hdr.r_per_group,
                hdr.x_groups,
                hdr.group_idx_x,
                hdr.pkg_idx_in_group,
                hdr.frame_pkt_idx,
                hdr.frame_total_pkts,
                hdr.frame_count,
                hdr.payload_offset.saturating_sub(24),
                raw.len(),
                &raw[..raw.len().min(32)]
            );
        }
    }

    pub(super) fn frame(
        &mut self,
        video_trace: bool,
        frame: &ReassembledVideoFrame,
        wire_codec: VideoWireCodec,
    ) {
        self.frames_ok += 1;
        if frame.fec_recovered {
            self.fec_ok += 1;
        }
        if frame.prior_frames_dropped {
            self.drops += 1;
        }
        self.last_orient = frame.orientation;
        if video_trace
            && (self.frames_ok <= 3
                || (frame.is_keyframe && self.kf_logged < 32)
                || (frame.fec_recovered && self.fec_logged < 16)
                || (frame.prior_frames_dropped && self.drop_logged < 16))
        {
            if frame.is_keyframe {
                self.kf_logged = self.kf_logged.saturating_add(1);
            }
            if frame.fec_recovered {
                self.fec_logged = self.fec_logged.saturating_add(1);
            }
            if frame.prior_frames_dropped {
                self.drop_logged = self.drop_logged.saturating_add(1);
            }
            eprintln!(
                "[wechat-call-video] rx frame #{} fidx={} codec={wire_codec:?} stream={} kf={} cfg={} fec={} drop={} orient={} bytes={}",
                self.frames_ok,
                frame.frame_index,
                frame.stream_id,
                frame.is_keyframe,
                frame.has_codec_config,
                frame.fec_recovered,
                frame.prior_frames_dropped,
                frame.orientation,
                frame.payload.len()
            );
        }
    }
}
