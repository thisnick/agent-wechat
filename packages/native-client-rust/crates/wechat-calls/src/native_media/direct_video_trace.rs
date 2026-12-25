//! Counters and log lines behind the opt-in `WX_CALL_VIDEO_TRACE=1` output of a
//! direct call.
use super::*;
use wechat_protocol::{
    calls::{
        rudp::RudpData,
        video_packet::{ReassembledVideoFrame, RsmPacketHeader},
    },
    protobuf::{self as p, Value},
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
    last_orient_logged: Option<u8>,
    vf_logged: u64,
    rudp_logged: u32,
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
            last_orient_logged: None,
            vf_logged: 0,
            rudp_logged: 0,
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
        ext_byte: u8,
        channel_stream_id: u8,
        raw: &[u8],
        hdr: &RsmPacketHeader,
    ) {
        if video_trace && hdr.is_virtual_frame {
            self.vf_logged = self.vf_logged.saturating_add(1);
            eprintln!(
                "{}",
                format_vf_trace_line(self.vf_logged, ext_byte, channel_stream_id, raw, hdr)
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

    pub(super) fn rudp_data(&mut self, video_trace: bool, data: &RudpData, raw: &[u8]) {
        if video_trace && self.rudp_logged < 32 {
            self.rudp_logged += 1;
            eprintln!("{}", format_rudp_trace_line(self.rudp_logged, data, raw));
        }
    }

    pub(super) fn frame(&mut self, video_trace: bool, frame: &ReassembledVideoFrame) {
        self.frames_ok += 1;
        if frame.fec_recovered {
            self.fec_ok += 1;
        }
        if frame.prior_frames_dropped {
            self.drops += 1;
        }
        let orient_changed = self
            .last_orient_logged
            .is_some_and(|prev| prev != frame.orientation);
        self.last_orient = frame.orientation;
        self.last_orient_logged = Some(frame.orientation);
        if video_trace
            && (self.frames_ok <= 3
                || orient_changed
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
                "[wechat-call-video] rx frame #{} fidx={} codec={:?} stream={} kf={} cfg={} fec={} drop={} orient={} bytes={}",
                self.frames_ok,
                frame.frame_index,
                frame.codec,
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

fn format_vf_trace_line(
    vf_count: u64,
    ext_byte: u8,
    channel_stream_id: u8,
    raw: &[u8],
    hdr: &RsmPacketHeader,
) -> String {
    let proto_tail = raw
        .get(hdr.payload_offset.saturating_add(0x80)..)
        .map_or(&[][..], |tail| &tail[..tail.len().min(64)]);
    format!(
        "[wechat-call-video] rx vf #{vf_count} ext_byte={ext_byte} ch_stream={channel_stream_id} hdr_stream={} fidx={} ts={} hdr_orient={} vf_orient={:?} x={} hdr={:02x?} proto={:02x?}",
        hdr.stream_id,
        hdr.frame_index,
        hdr.timestamp_ms,
        hdr.orientation,
        hdr.virtual_frame_orientation,
        hdr.x_groups,
        &raw[..raw.len().min(32)],
        proto_tail,
    )
}

fn format_rudp_trace_line(count: u32, data: &RudpData, raw: &[u8]) -> String {
    let (app_cmd, app_len, client_ver) = parse_rudp_app_trace(raw);
    format!(
        "[wechat-call-video] rx rudp #{count} stream={} pkt={} cmd={:?} len={} app_cmd={app_cmd:?} app_len={app_len:?} client_ver={client_ver:?}",
        data.stream_id, data.pkt_num, data.cmd_type, data.payload_len
    )
}

/// Inspect an inbound `0x50` RUDP data packet for trace diagnostics: extracts the nested
/// app-command tag and length, plus the numeric peer client version only for `app_cmd == 8`.
/// Device model strings and other payloads are never formatted into logs.
fn parse_rudp_app_trace(raw: &[u8]) -> (Option<u64>, Option<usize>, Option<String>) {
    let Ok(outer) = p::decode(raw) else {
        return (None, None, None);
    };
    let Ok(Some(content)) = p::optional_data(&outer, 4) else {
        return (None, None, None);
    };
    let Ok(raw_pkt) = p::decode(content) else {
        return (None, None, None);
    };
    let Ok(Some(body)) = p::optional_data(&raw_pkt, 3) else {
        return (None, None, None);
    };
    let Ok(cmd) = p::decode(body) else {
        return (None, None, None);
    };
    let is_app_cmd = matches!(p::optional(&cmd, 1), Ok(Some(Value::Varint(2))));
    if !is_app_cmd {
        return (None, None, None);
    }
    let Ok(Some(app_bytes)) = p::optional_data(&cmd, 2) else {
        return (None, None, None);
    };
    let Ok(app) = p::decode(app_bytes) else {
        return (None, None, None);
    };
    let app_cmd = match p::optional(&app, 1) {
        Ok(Some(Value::Varint(v))) => Some(*v),
        _ => None,
    };
    let app_buf = p::optional_data(&app, 2).ok().flatten();
    let app_len = app_buf.map(<[u8]>::len);
    let client_ver = if app_cmd == Some(8) {
        app_buf.and_then(format_client_version_bytes)
    } else {
        None
    };
    (app_cmd, app_len, client_ver)
}

fn format_client_version_bytes(buf: &[u8]) -> Option<String> {
    if buf.len() == 4 {
        let ver = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        return Some(format!("0x{ver:08x}"));
    }
    if !buf.is_empty() && buf.len() <= 16 && buf.iter().all(u8::is_ascii_digit) {
        let text = std::str::from_utf8(buf).ok()?;
        return Some(match text.parse::<u32>() {
            Ok(ver) => format!("0x{ver:08x}"),
            Err(_) => text.to_owned(),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::calls::{
        rudp::parse_rudp_data,
        video_packet::{parse_rsm_packet_header, RsmVideoPacketizer, VideoWireCodec},
    };

    #[test]
    fn traces_every_virtual_frame_orientation_packet_and_frame_orientation_change() {
        let mut trace = DirectVideoTrace::new(Instant::now());
        let mut p1 = RsmVideoPacketizer::new(7, 1).with_orientation(1);
        let mut p2 = RsmVideoPacketizer::new(7, 1).with_orientation(2);
        let vf1 = p1
            .build_orientation_metadata_packet(VideoWireCodec::H265, 100, 15)
            .unwrap();
        let vf2 = p2
            .build_orientation_metadata_packet(VideoWireCodec::H265, 1100, 15)
            .unwrap();
        let h1 = parse_rsm_packet_header(&vf1).unwrap();
        let h2 = parse_rsm_packet_header(&vf2).unwrap();
        trace.rsm_header(true, 0, 1, &vf1, &h1);
        trace.rsm_header(true, 0, 1, &vf2, &h2);
        assert_eq!(trace.vf_logged, 2);

        let line1 = format_vf_trace_line(1, 0, 1, &vf1, &h1);
        let line2 = format_vf_trace_line(2, 0, 1, &vf2, &h2);
        assert!(line1.contains("rx vf #1") && line1.contains("vf_orient=Some(1)"));
        assert!(line2.contains("rx vf #2") && line2.contains("vf_orient=Some(2)"));
        assert!(line2.contains("proto=["));

        for (idx, orient) in [(1, 1), (2, 1), (3, 1), (4, 2)] {
            trace.frame(
                true,
                &ReassembledVideoFrame {
                    codec: VideoWireCodec::H265,
                    member_id: 7,
                    stream_id: 1,
                    frame_index: idx,
                    timestamp_ms: idx * 66,
                    orientation: orient,
                    prior_frames_dropped: false,
                    fec_recovered: false,
                    is_keyframe: idx == 1,
                    has_codec_config: idx == 1,
                    payload: vec![0, 0, 0, 1, 0x02, 0x01],
                },
            );
        }
        assert_eq!(trace.frames_ok, 4);
        assert_eq!(trace.last_orient, 2);
        assert_eq!(trace.last_orient_logged, Some(2));
    }

    #[test]
    fn traces_rudp_client_version_without_leaking_device_model() {
        // Hand-constructed raw 0x50 RUDP data packet from wire layout (not produced by
        // our encoder): RudpPkt{f1=1, f2=0, f4=RudpRawPkt{f1=0, f2=1, f3=RudpCmd{f1=2,
        // f2=app{f1=8, f2=LE32(0xf260_0001)}}}}.
        let ver_le_pkt: &[u8] = &[
            0x08, 0x01, 0x10, 0x00, 0x22, 0x12, 0x08, 0x00, 0x10, 0x01, 0x1a, 0x0c, 0x08, 0x02,
            0x12, 0x08, 0x08, 0x08, 0x12, 0x04, 0x01, 0x00, 0x60, 0xf2,
        ];
        let ver_le_data = parse_rudp_data(ver_le_pkt).unwrap().unwrap();
        let line_le = format_rudp_trace_line(1, &ver_le_data, ver_le_pkt);
        assert!(line_le.contains("cmd=Some(2)"));
        assert!(line_le.contains("app_cmd=Some(8)"));
        assert!(line_le.contains("client_ver=Some(\"0xf2600001\")"));

        let build_rudp_app = |pkt_num: u64, app_cmd: u64, app_buf: &[u8]| {
            let app = p::message(&[p::uint(1, app_cmd), p::bytes(2, app_buf)]).unwrap();
            let cmd = p::message(&[p::uint(1, 2), p::bytes(2, &app)]).unwrap();
            let raw = p::message(&[p::uint(1, 0), p::uint(2, pkt_num), p::bytes(3, &cmd)]).unwrap();
            p::message(&[p::uint(1, 1), p::uint(2, 0), p::bytes(4, &raw)]).unwrap()
        };

        // ASCII decimal client version (671088641 == 0x28000001).
        let ver_ascii_pkt = build_rudp_app(2, 8, b"671088641");
        let ver_ascii_data = parse_rudp_data(&ver_ascii_pkt).unwrap().unwrap();
        let line_ascii = format_rudp_trace_line(2, &ver_ascii_data, &ver_ascii_pkt);
        assert!(line_ascii.contains("app_cmd=Some(8)"));
        assert!(line_ascii.contains("client_ver=Some(\"0x28000001\")"));

        // Device model packet (app_cmd = 9) logs tag and byte length only, never the string.
        let model_pkt = build_rudp_app(3, 9, b"PrivatePhoneModel");
        let model_data = parse_rudp_data(&model_pkt).unwrap().unwrap();
        let line_model = format_rudp_trace_line(3, &model_data, &model_pkt);
        assert!(line_model.contains("app_cmd=Some(9)"));
        assert!(line_model.contains("app_len=Some(17)"));
        assert!(line_model.contains("client_ver=None"));
        assert!(!line_model.contains("PrivatePhoneModel"));

        let mut trace = DirectVideoTrace::new(Instant::now());
        trace.rudp_data(true, &ver_le_data, ver_le_pkt);
        trace.rudp_data(true, &model_data, &model_pkt);
        assert_eq!(trace.rudp_logged, 2);
    }
}
