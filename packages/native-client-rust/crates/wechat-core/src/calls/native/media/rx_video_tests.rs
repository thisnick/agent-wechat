use super::*;
use crate::call_types::{
    CallAudioFormat, CallCapabilities, CallCommand, CallCommandStatus, CallEvent, CallState,
    CallTarget, CallType, CallVideoCapabilities, CallVideoMode,
};
use crate::calls::ownership::{AccountAuthority, CallIdentity};
use crate::calls::pcm_envelope::{video_rotation_degrees, MediaPayloadKind, WireMediaFrame};
use crate::calls::service::{
    BackendAudioRequest, BackendOutcome, BackendRequest, CallBackend, CallService,
    CallServiceError, MediaDelivery,
};
use std::future::Future;
use std::pin::Pin;
use std::process::Command;
use wechat_calls::video_codec::{find_ffmpeg, probe_video_capabilities};
use wechat_protocol::calls::video_packet::VideoWireCodec;

type BoxBackendFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

struct BitWriter {
    bytes: Vec<u8>,
    bit_pos: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit_pos: 0,
        }
    }

    fn write_bits(&mut self, value: u32, count: u32) {
        for shift in (0..count).rev() {
            let bit = ((value >> shift) & 1) as u8;
            if self.bit_pos.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let idx = self.bit_pos / 8;
            self.bytes[idx] |= bit << (7 - (self.bit_pos % 8));
            self.bit_pos += 1;
        }
    }

    fn write_ue(&mut self, value: u32) {
        let code = value + 1;
        let bits = 32 - code.leading_zeros();
        for _ in 0..(bits - 1) {
            self.write_bits(0, 1);
        }
        self.write_bits(code, bits);
    }

    fn write_se(&mut self, value: i32) {
        let code = if value <= 0 {
            (-value) as u32 * 2
        } else {
            (value as u32) * 2 - 1
        };
        self.write_ue(code);
    }

    fn into_annexb(self) -> Vec<u8> {
        let mut out = vec![0, 0, 0, 1];
        let mut zeros = 0;
        for byte in self.bytes {
            if zeros >= 2 && byte <= 3 {
                out.push(3);
                zeros = 0;
            }
            out.push(byte);
            zeros = if byte == 0 { zeros + 1 } else { 0 };
        }
        out
    }
}

/// Build a spec-conforming ITU-T H.265 SPS NALU (section 7.3.2.2.1) for testing
/// sub-layer headers and conformance window cropping.
fn build_hevc_sps(
    sub_layers_minus1: u32,
    coded_w: u32,
    coded_h: u32,
    crop: Option<(u32, u32, u32, u32)>,
) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write_bits(33 << 1, 8); // NAL header byte 0 (SPS = 33)
    w.write_bits(1, 8); // NAL header byte 1 (nuh_temporal_id_plus1 = 1)
    w.write_bits(0, 4); // sps_video_parameter_set_id
    w.write_bits(sub_layers_minus1, 3);
    w.write_bits(1, 1); // sps_temporal_id_nesting_flag
                        // general profile + tier + compatibility + constraint flags (88 bits) + level (8 bits)
    for _ in 0..12 {
        w.write_bits(0, 8);
    }
    if sub_layers_minus1 > 0 {
        for _ in 0..sub_layers_minus1 {
            w.write_bits(1, 1); // sub_layer_profile_present_flag
            w.write_bits(1, 1); // sub_layer_level_present_flag
        }
        for _ in sub_layers_minus1..8 {
            w.write_bits(0, 2); // reserved_zero_2bits
        }
        for _ in 0..sub_layers_minus1 {
            for _ in 0..12 {
                w.write_bits(0, 8); // 88-bit profile + 8-bit level
            }
        }
    }
    w.write_ue(0); // sps_seq_parameter_set_id
    w.write_ue(1); // chroma_format_idc = 4:2:0
    w.write_ue(coded_w);
    w.write_ue(coded_h);
    if let Some((left, right, top, bottom)) = crop {
        w.write_bits(1, 1);
        w.write_ue(left);
        w.write_ue(right);
        w.write_ue(top);
        w.write_ue(bottom);
    } else {
        w.write_bits(0, 1);
    }
    w.into_annexb()
}

/// Build a spec-conforming ITU-T H.264 SPS NALU (section 7.3.2.1.1) for testing
/// High-profile scaling lists, `pic_order_cnt_type == 1`, and frame cropping.
fn build_h264_sps(
    profile: u32,
    with_scaling_list: bool,
    poc_type: u32,
    mb_w: u32,
    mb_h: u32,
    crop: Option<(u32, u32, u32, u32)>,
) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write_bits(0x67, 8); // NAL header (SPS = 7)
    w.write_bits(profile, 8);
    w.write_bits(0, 8); // constraint flags
    w.write_bits(40, 8); // level 4.0
    w.write_ue(0); // seq_parameter_set_id
    if profile == 100 {
        w.write_ue(1); // chroma_format_idc = 4:2:0
        w.write_ue(0); // bit_depth_luma_minus8
        w.write_ue(0); // bit_depth_chroma_minus8
        w.write_bits(0, 1); // qpprime_y_zero_transform_bypass_flag
        if with_scaling_list {
            w.write_bits(1, 1); // seq_scaling_matrix_present_flag
            for i in 0..8 {
                if i == 0 {
                    w.write_bits(1, 1); // first 4x4 list present, terminates immediately with 0
                    w.write_se(-8); // next_scale = (8 - 8) % 256 = 0 -> rest omitted
                } else {
                    w.write_bits(0, 1);
                }
            }
        } else {
            w.write_bits(0, 1);
        }
    }
    w.write_ue(0); // log2_max_frame_num_minus4
    w.write_ue(poc_type);
    match poc_type {
        0 => w.write_ue(0),
        1 => {
            w.write_bits(0, 1); // delta_pic_order_always_zero_flag
            w.write_se(0); // offset_for_non_ref_pic
            w.write_se(0); // offset_for_top_to_bottom_field
            w.write_ue(2); // num_ref_frames_in_pic_order_cnt_cycle
            w.write_se(2);
            w.write_se(-2);
        }
        _ => {}
    }
    w.write_ue(1); // max_num_ref_frames
    w.write_bits(0, 1); // gaps_in_frame_num_value_allowed_flag
    w.write_ue(mb_w - 1);
    w.write_ue(mb_h - 1);
    w.write_bits(1, 1); // frame_mbs_only_flag = 1
    w.write_bits(1, 1); // direct_8x8_inference_flag
    if let Some((left, right, top, bottom)) = crop {
        w.write_bits(1, 1);
        w.write_ue(left);
        w.write_ue(right);
        w.write_ue(top);
        w.write_ue(bottom);
    } else {
        w.write_bits(0, 1);
    }
    w.into_annexb()
}

fn hex_bytes(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn sps_parser_applies_cropping_sub_layers_and_h264_extensions() {
    // External cropped 1080x1920 SPS fixtures produced by ffmpeg's libx264 (High profile,
    // coded 1088x1920 with 8px right crop) and libx265 (coded 1088x1920 with 8px right
    // conformance crop), always verified without needing FFmpeg installed.
    const H264_1080X1920_X264_SPS: &str =
        "0000000167640028acd9404403c797c044000003000400000300783c60c658";
    const H265_1080X1920_X265_SPS: &str =
        "00000001420101016000000300900000030000030078a0021c801e0596566924caf0168080000003008000000784";
    assert_eq!(
        sequence_picture_size(VideoCodec::H264, &hex_bytes(H264_1080X1920_X264_SPS)),
        Some((1080, 1920))
    );
    assert_eq!(
        sequence_picture_size(VideoCodec::H265, &hex_bytes(H265_1080X1920_X265_SPS)),
        Some((1080, 1920))
    );

    // HEVC 1088x1920 with 8-pixel right conformance crop -> 1080x1920, with sub-layers > 0.
    let hevc_cropped = build_hevc_sps(1, 1088, 1920, Some((0, 4, 0, 0)));
    assert_eq!(
        sequence_picture_size(VideoCodec::H265, &hevc_cropped),
        Some((1080, 1920))
    );
    // H.264 High profile with scaling list, poc_type=1, and 1920x1088 cropped to 1920x1080.
    let h264_high = build_h264_sps(100, true, 1, 120, 68, Some((0, 0, 0, 4)));
    assert_eq!(
        sequence_picture_size(VideoCodec::H264, &h264_high),
        Some((1920, 1080))
    );
    // Portrait H.264 1088x1920 cropped to 1080x1920.
    let h264_portrait = build_h264_sps(66, false, 0, 68, 120, Some((0, 4, 0, 0)));
    assert_eq!(
        sequence_picture_size(VideoCodec::H264, &h264_portrait),
        Some((1080, 1920))
    );
    // Multi-SPS access unit reports the componentwise edge envelope in both orders so
    // incomparable aspect ratios (e.g. 640x360 + 540x540 vs 640x480) cannot fail open.
    let sd_wide = build_hevc_sps(0, 640, 360, None);
    let square_tall = build_hevc_sps(0, 540, 540, None);
    let sd_fmt = CallVideoFormat {
        codec: CallVideoCodec::H265,
        mode: CallVideoMode::Passthrough,
        max_width: 640,
        max_height: 480,
        max_fps: 15,
        bitrate_kbps: None,
        rotation_degrees: None,
    };
    for (first, second) in [(&sd_wide, &square_tall), (&square_tall, &sd_wide)] {
        let mut combined = first.clone();
        combined.extend_from_slice(second);
        let env = sequence_edge_envelope(VideoCodec::H265, &combined);
        assert_eq!(env, Some((640, 540)));
        assert!(!fits_video_bounds(env.unwrap(), sd_fmt));
    }
    let mut poisoned = build_hevc_sps(0, 480, 640, None);
    poisoned.extend_from_slice(&[0, 0, 0, 1, 0x42, 0x01, 0xff]);
    assert_eq!(sequence_edge_envelope(VideoCodec::H265, &poisoned), None);

    // Non-zero forbidden_zero_bit (H.264) or nuh_layer_id > 0 (H.265 Annex F) fail closed.
    let mut bad_h264 = h264_portrait.clone();
    bad_h264[4] |= 0x80;
    assert_eq!(sequence_picture_size(VideoCodec::H264, &bad_h264), None);
    let mut multilayer_hevc = build_hevc_sps(0, 480, 640, None);
    multilayer_hevc[5] |= 0x08; // nuh_layer_id = 1
    assert_eq!(
        sequence_picture_size(VideoCodec::H265, &multilayer_hevc),
        None
    );

    // Excessive conformance/frame cropping (e.g. 8192x8192 cropped to 640x480) fails closed.
    let huge_crop_hevc = build_hevc_sps(0, 8192, 8192, Some((0, 3776, 0, 3856)));
    assert_eq!(
        sequence_picture_size(VideoCodec::H265, &huge_crop_hevc),
        None
    );

    // Trailing bare 4-byte start code must not leak a 0x00 byte into a truncated SPS.
    let mut truncated = build_hevc_sps(0, 480, 640, None);
    truncated.pop();
    truncated.extend_from_slice(&[0, 0, 0, 1]);
    assert_eq!(sequence_picture_size(VideoCodec::H265, &truncated), None);
}

#[test]
fn fits_video_bounds_checks_orientation_independent_edges() {
    let fmt = |max_width: u16, max_height: u16| CallVideoFormat {
        codec: CallVideoCodec::H265,
        mode: CallVideoMode::Passthrough,
        max_width,
        max_height,
        max_fps: 15,
        bitrate_kbps: None,
        rotation_degrees: None,
    };
    let sd = fmt(640, 480);
    assert!(fits_video_bounds((640, 480), sd));
    assert!(fits_video_bounds((480, 640), sd));
    assert!(fits_video_bounds((360, 640), sd));
    assert!(fits_video_bounds((480, 480), sd));
    assert!(!fits_video_bounds((640, 640), sd));
    assert!(!fits_video_bounds((1080, 1920), sd));
    assert!(!fits_video_bounds((720, 1280), sd));

    let hd = fmt(1920, 1080);
    assert!(fits_video_bounds((1920, 1080), hd));
    assert!(fits_video_bounds((1080, 1920), hd));
    assert!(fits_video_bounds((480, 640), hd));
    // 4:3 HD streams (such as iPad cameras) fit inside 1920x1080 in either orientation.
    assert!(fits_video_bounds((960, 720), hd));
    assert!(fits_video_bounds((720, 960), hd));
    assert!(fits_video_bounds((1280, 960), hd));
    assert!(fits_video_bounds((960, 1280), hd));
    assert!(fits_video_bounds((1440, 1080), hd));
    assert!(fits_video_bounds((1080, 1440), hd));
    assert!(!fits_video_bounds((1088, 1920), hd));

    let small = fmt(320, 240);
    assert!(fits_video_bounds((240, 320), small));
    assert!(!fits_video_bounds((480, 640), small));
}

struct TestBackend {
    sink: Mutex<Option<BackendSink>>,
}

impl CallBackend for TestBackend {
    fn authority(&self, account: &str) -> Option<AccountAuthority> {
        Some(AccountAuthority {
            account_id: account.into(),
            generation: "g1".into(),
        })
    }
    fn capabilities(&self, _account: &str) -> CallCapabilities {
        CallCapabilities {
            direct_audio: true,
            direct_video: true,
            ..Default::default()
        }
    }
    fn submit(
        &self,
        _request: BackendRequest,
        sink: BackendSink,
    ) -> BoxBackendFuture<std::result::Result<BackendOutcome, CallServiceError>> {
        *self.sink.lock().unwrap() = Some(sink);
        Box::pin(async { Ok(BackendOutcome::Connected) })
    }
    fn send_audio(
        &self,
        _request: BackendAudioRequest,
    ) -> BoxBackendFuture<std::result::Result<(), CallServiceError>> {
        Box::pin(async { Ok(()) })
    }
    fn stop(
        &self,
        _identity: CallIdentity,
    ) -> BoxBackendFuture<std::result::Result<BackendOutcome, CallServiceError>> {
        Box::pin(async { Ok(BackendOutcome::Ended) })
    }
}

async fn setup_direct_video_session(
    rx_codecs: Vec<CallVideoCodec>,
    max_width: Option<u16>,
    max_height: Option<u16>,
    wire_codec: CallVideoCodec,
) -> (
    Arc<CallService>,
    crate::calls::service::ControlConnection,
    crate::calls::service::MediaConnection,
    BackendSink,
    CallVideoFormat,
) {
    let backend = Arc::new(TestBackend {
        sink: Mutex::new(None),
    });
    let service = Arc::new(CallService::new(backend.clone()));
    let mut client = service.connect("a", "owner", true).await.unwrap();
    let _hello = client.events.recv().await.unwrap();
    service
        .command(
            &client.client_id,
            CallCommand::Ready {
                request_id: "ready-1".into(),
                ready: true,
                format: CallAudioFormat::default(),
                scope: None,
                video: Some(CallVideoCapabilities {
                    send_codecs: vec![wire_codec],
                    receive_codecs: rx_codecs,
                    max_width,
                    max_height,
                    max_fps: Some(15),
                }),
            },
        )
        .await
        .unwrap();
    loop {
        if let Some(CallEvent::CommandResult {
            request_id, status, ..
        }) = client.events.recv().await
        {
            if request_id == "ready-1" {
                assert_eq!(status, CallCommandStatus::Accepted);
                break;
            }
        }
    }
    service
        .command(
            &client.client_id,
            CallCommand::Dial {
                request_id: "dial-1".into(),
                target: CallTarget::Direct {
                    contact_id: "peer".into(),
                },
                call_type: CallType::Video,
                camera_enabled: Some(true),
                muted: Some(true),
            },
        )
        .await
        .unwrap();
    let (call_id, token) = loop {
        if let Some(CallEvent::CommandResult {
            request_id,
            call_id,
            owner_token,
            ..
        }) = client.events.recv().await
        {
            if request_id == "dial-1" {
                break (call_id.unwrap(), owner_token.unwrap());
            }
        }
    };
    loop {
        if let Some(CallEvent::State { call }) = client.events.recv().await {
            if call.state == CallState::Connected {
                break;
            }
        }
    }
    let sink = backend.sink.lock().unwrap().clone().unwrap();
    sink.set_video_wire_codec(wire_codec).await.unwrap();
    let (_, recv_fmt) = sink.negotiated_video_formats().unwrap();
    let recv_fmt = recv_fmt.expect("negotiated receive format");
    let media = service
        .attach_media("a", "owner", &call_id, &client.client_id, &token)
        .await
        .unwrap();
    (service, client, media, sink, recv_fmt)
}

fn encode_rotated_wire_keyframe(src_w: u16, src_h: u16, codec: VideoCodec) -> Vec<u8> {
    let ffmpeg = find_ffmpeg().expect("ffmpeg installed");
    let jpg = Command::new(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={src_w}x{src_h}:rate=15:duration=1"),
            "-frames:v",
            "1",
            "-c:v",
            "mjpeg",
            "-q:v",
            "5",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .output()
        .unwrap();
    assert!(jpg.status.success() && !jpg.stdout.is_empty());
    let mut enc = VideoTranscoder::start_with_edge_limits(TranscodeConfig {
        from: VideoCodec::Jpeg,
        to: codec,
        width: src_w,
        height: src_h,
        fps: 15,
        bitrate_kbps: 2400,
        rotation: VideoRotation::Deg270,
    })
    .unwrap();
    enc.push(&jpg.stdout).unwrap();
    enc.finish_input();
    enc.recv().expect("encoded keyframe").bytes
}

fn decode_picture_size(kind: MediaPayloadKind, bytes: &[u8]) -> (u32, u32) {
    let ffmpeg = find_ffmpeg().expect("ffmpeg installed");
    let fmt = match kind {
        MediaPayloadKind::H265AnnexB => "hevc",
        MediaPayloadKind::H264AnnexB => "h264",
        MediaPayloadKind::Jpeg => "mjpeg",
        other => panic!("unexpected video payload kind: {other:?}"),
    };
    let mut child = Command::new(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            fmt,
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-c:v",
            "png",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(bytes).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "ffmpeg decode failed for {fmt}");
    // PNG IHDR width/height live at big-endian bytes 16..24.
    assert!(out.stdout.len() >= 24 && &out.stdout[..8] == b"\x89PNG\r\n\x1a\n");
    let w = u32::from_be_bytes(out.stdout[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(out.stdout[20..24].try_into().unwrap());
    (w, h)
}

fn wire_frame(codec: VideoWireCodec, frame_index: u32, payload: Vec<u8>) -> ReassembledVideoFrame {
    ReassembledVideoFrame {
        codec,
        member_id: 2,
        stream_id: 1,
        frame_index,
        timestamp_ms: frame_index * 66,
        orientation: 1,
        prior_frames_dropped: false,
        fec_recovered: false,
        is_keyframe: true,
        has_codec_config: true,
        payload,
    }
}

async fn recv_next_video(
    media: &mut crate::calls::service::MediaConnection,
) -> (MediaPayloadKind, u16, Vec<u8>) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let MediaDelivery::Audio(frame) = media.frames.recv_delivery().await.unwrap() {
                let wire = WireMediaFrame::decode(&frame.bytes).unwrap();
                if wire.header.track_id == VIDEO_RECEIVE_TRACK_BASE {
                    break (
                        wire.kind,
                        video_rotation_degrees(wire.flags),
                        wire.payload().to_vec(),
                    );
                }
            }
        }
    })
    .await
    .expect("expected delivered video frame")
}

#[tokio::test]
async fn passthrough_enforces_receive_bounds_across_hd_sd_small_and_transitions() {
    let caps = probe_video_capabilities();
    if !caps.can_transcode(VideoCodec::Jpeg, VideoCodec::H265)
        || !caps.h265_decode
        || !caps.h265_encode
    {
        return;
    }

    let hevc_1080 = encode_rotated_wire_keyframe(1920, 1080, VideoCodec::H265);
    let hevc_sd = encode_rotated_wire_keyframe(640, 480, VideoCodec::H265);
    assert_eq!(
        sequence_picture_size(VideoCodec::H265, &hevc_1080),
        Some((1080, 1920))
    );
    assert_eq!(
        sequence_picture_size(VideoCodec::H265, &hevc_sd),
        Some((480, 640))
    );

    // 1. Direct HD client (1920x1080) receives 1080x1920 (90deg) via zero-copy passthrough.
    {
        let (_svc, _client, mut media, sink, fmt) = setup_direct_video_session(
            vec![CallVideoCodec::H265],
            Some(1920),
            Some(1080),
            CallVideoCodec::H265,
        )
        .await;
        assert_eq!((fmt.max_width, fmt.max_height), (1920, 1080));
        let (kf_tx, kf_rx) = mpsc::sync_channel(8);
        let bridge = VideoRxBridge::new(
            Some(2),
            Some(fmt),
            kf_rx,
            kf_tx,
            None,
            None,
            None,
            false,
            Some((sink, tokio::runtime::Handle::current())),
        );
        bridge.receive_frame(wire_frame(VideoWireCodec::H265, 1, hevc_1080.clone()));
        let (kind, rot, payload) = recv_next_video(&mut media).await;
        bridge.shutdown();
        assert_eq!((kind, rot), (MediaPayloadKind::H265AnnexB, 90));
        assert_eq!(payload, hevc_1080);
        assert_eq!(decode_picture_size(kind, &payload), (1080, 1920));
    }

    // 2. Older SD-only client (omitted dims -> 640x480) passes SD 480x640 straight through,
    //    downscales HD 1080x1920 to 360x640, and resumes passthrough when returning to SD 480x640.
    {
        let (_svc, _client, mut media, sink, fmt) = setup_direct_video_session(
            vec![CallVideoCodec::H265],
            None,
            None,
            CallVideoCodec::H265,
        )
        .await;
        assert_eq!((fmt.max_width, fmt.max_height), (640, 480));
        let (kf_tx, kf_rx) = mpsc::sync_channel(8);
        let bridge = VideoRxBridge::new(
            Some(2),
            Some(fmt),
            kf_rx,
            kf_tx,
            None,
            None,
            None,
            false,
            Some((sink, tokio::runtime::Handle::current())),
        );
        // SD fits -> byte-identical passthrough.
        bridge.receive_frame(wire_frame(VideoWireCodec::H265, 1, hevc_sd.clone()));
        let (kind, rot, payload) = recv_next_video(&mut media).await;
        assert_eq!((kind, rot), (MediaPayloadKind::H265AnnexB, 90));
        assert_eq!(payload, hevc_sd);

        // HD exceeds 640x480 -> downscaled to 360x640 HEVC.
        bridge.receive_frame(wire_frame(VideoWireCodec::H265, 2, hevc_1080.clone()));
        let (kind, rot, payload) = recv_next_video(&mut media).await;
        assert_eq!((kind, rot), (MediaPayloadKind::H265AnnexB, 90));
        assert_ne!(payload, hevc_1080);
        assert_eq!(decode_picture_size(kind, &payload), (360, 640));

        // Back to SD -> byte-identical passthrough resumes cleanly.
        bridge.receive_frame(wire_frame(VideoWireCodec::H265, 3, hevc_sd.clone()));
        let (kind, rot, payload) = recv_next_video(&mut media).await;
        bridge.shutdown();
        assert_eq!((kind, rot), (MediaPayloadKind::H265AnnexB, 90));
        assert_eq!(payload, hevc_sd);
    }

    // 3. Small-cap client (320x240) downscales HD 1080x1920 to 180x320.
    {
        let (_svc, _client, mut media, sink, fmt) = setup_direct_video_session(
            vec![CallVideoCodec::H265],
            Some(320),
            Some(240),
            CallVideoCodec::H265,
        )
        .await;
        assert_eq!((fmt.max_width, fmt.max_height), (320, 240));
        let (kf_tx, kf_rx) = mpsc::sync_channel(8);
        let bridge = VideoRxBridge::new(
            Some(2),
            Some(fmt),
            kf_rx,
            kf_tx,
            None,
            None,
            None,
            false,
            Some((sink, tokio::runtime::Handle::current())),
        );
        bridge.receive_frame(wire_frame(VideoWireCodec::H265, 1, hevc_1080.clone()));
        let (kind, rot, payload) = recv_next_video(&mut media).await;
        bridge.shutdown();
        assert_eq!((kind, rot), (MediaPayloadKind::H265AnnexB, 90));
        assert_eq!(decode_picture_size(kind, &payload), (180, 320));
    }

    // 4. Transcoded JPEG receive uses edge limits: 1080x1920 -> 360x640, SD 480x640 -> 480x640.
    // (Tested separately in `transcoded_rx_uses_edge_limits_for_rotated_pictures`.)
}

#[tokio::test]
async fn transcoded_rx_uses_edge_limits_for_rotated_pictures() {
    let caps = probe_video_capabilities();
    if !caps.can_transcode(VideoCodec::Jpeg, VideoCodec::H265)
        || !caps.h265_decode
        || !caps.jpeg_encode
    {
        return;
    }
    let hevc_1080 = encode_rotated_wire_keyframe(1920, 1080, VideoCodec::H265);
    let hevc_sd = encode_rotated_wire_keyframe(640, 480, VideoCodec::H265);

    let (_svc, _client, mut media, sink, fmt) = setup_direct_video_session(
        vec![CallVideoCodec::Jpeg],
        Some(1920),
        Some(1080),
        CallVideoCodec::H265,
    )
    .await;
    assert_eq!((fmt.max_width, fmt.max_height), (640, 480));
    let (kf_tx, kf_rx) = mpsc::sync_channel(8);
    let bridge = VideoRxBridge::new(
        Some(2),
        Some(fmt),
        kf_rx,
        kf_tx,
        None,
        None,
        None,
        false,
        Some((sink, tokio::runtime::Handle::current())),
    );
    bridge.receive_frame(wire_frame(VideoWireCodec::H265, 1, hevc_1080.clone()));
    let (kind, rot, payload) = recv_next_video(&mut media).await;
    assert_eq!((kind, rot), (MediaPayloadKind::Jpeg, 90));
    assert_eq!(decode_picture_size(kind, &payload), (360, 640));
    bridge.shutdown();

    let (_svc, _client, mut media, sink, fmt) = setup_direct_video_session(
        vec![CallVideoCodec::Jpeg],
        Some(640),
        Some(480),
        CallVideoCodec::H265,
    )
    .await;
    let (kf_tx, kf_rx) = mpsc::sync_channel(8);
    let bridge = VideoRxBridge::new(
        Some(2),
        Some(fmt),
        kf_rx,
        kf_tx,
        None,
        None,
        None,
        false,
        Some((sink, tokio::runtime::Handle::current())),
    );
    bridge.receive_frame(wire_frame(VideoWireCodec::H265, 1, hevc_sd));
    let (kind, rot, payload) = recv_next_video(&mut media).await;
    bridge.shutdown();
    assert_eq!((kind, rot), (MediaPayloadKind::Jpeg, 90));
    assert_eq!(decode_picture_size(kind, &payload), (480, 640));

    // Transcoded H.265 -> H.264 for an SD-only client also enforces 640x480 edge limits.
    if caps.h264_encode {
        let (_svc, _client, mut media, sink, fmt) = setup_direct_video_session(
            vec![CallVideoCodec::H264],
            Some(640),
            Some(480),
            CallVideoCodec::H265,
        )
        .await;
        assert_eq!(
            (fmt.codec, fmt.mode, fmt.max_width, fmt.max_height),
            (CallVideoCodec::H264, CallVideoMode::Transcoded, 640, 480)
        );
        let (kf_tx, kf_rx) = mpsc::sync_channel(8);
        let bridge = VideoRxBridge::new(
            Some(2),
            Some(fmt),
            kf_rx,
            kf_tx,
            None,
            None,
            None,
            false,
            Some((sink, tokio::runtime::Handle::current())),
        );
        bridge.receive_frame(wire_frame(VideoWireCodec::H265, 1, hevc_1080));
        let (kind, rot, payload) = recv_next_video(&mut media).await;
        bridge.shutdown();
        assert_eq!((kind, rot), (MediaPayloadKind::H264AnnexB, 90));
        assert_eq!(decode_picture_size(kind, &payload), (360, 640));
    }
}

#[tokio::test]
async fn h264_wire_passthrough_enforces_hd_and_sd_receive_bounds() {
    let caps = probe_video_capabilities();
    if !caps.can_transcode(VideoCodec::Jpeg, VideoCodec::H264)
        || !caps.h264_decode
        || !caps.h264_encode
    {
        return;
    }
    let h264_1080 = encode_rotated_wire_keyframe(1920, 1080, VideoCodec::H264);
    assert_eq!(
        sequence_picture_size(VideoCodec::H264, &h264_1080),
        Some((1080, 1920))
    );

    // SD-only H.264 passthrough client downscales 1080x1920 to 360x640.
    let (_svc, _client, mut media, sink, fmt) = setup_direct_video_session(
        vec![CallVideoCodec::H264],
        Some(640),
        Some(480),
        CallVideoCodec::H264,
    )
    .await;
    assert_eq!(
        (fmt.codec, fmt.mode, fmt.max_width, fmt.max_height),
        (CallVideoCodec::H264, CallVideoMode::Passthrough, 640, 480)
    );
    let (kf_tx, kf_rx) = mpsc::sync_channel(8);
    let bridge = VideoRxBridge::new(
        Some(2),
        Some(fmt),
        kf_rx,
        kf_tx,
        None,
        None,
        None,
        false,
        Some((sink, tokio::runtime::Handle::current())),
    );
    bridge.receive_frame(wire_frame(VideoWireCodec::H264, 1, h264_1080));
    let (kind, rot, payload) = recv_next_video(&mut media).await;
    bridge.shutdown();
    assert_eq!((kind, rot), (MediaPayloadKind::H264AnnexB, 90));
    assert_eq!(decode_picture_size(kind, &payload), (360, 640));
}

#[tokio::test]
async fn oversized_or_unparseable_passthrough_fails_closed_when_reencode_unavailable() {
    let (_svc, _client, mut media, sink, fmt) = setup_direct_video_session(
        vec![CallVideoCodec::H265],
        Some(640),
        Some(480),
        CallVideoCodec::H265,
    )
    .await;
    let mut tracks = BTreeMap::new();
    tracks.insert(VIDEO_RECEIVE_TRACK_BASE, RxTrackBridge::new(1));
    let mut early_cache = EarlyConferenceFrameCache::new();
    let (kf_tx, _kf_rx) = mpsc::sync_channel(8);
    let runtime = tokio::runtime::Handle::current();

    let mut hd_idr = build_hevc_sps(0, 1088, 1920, Some((0, 4, 0, 0)));
    hd_idr.extend_from_slice(&[0, 0, 0, 1, 0x26, 0x01, 0xaa]);
    let hd_p = vec![0, 0, 0, 1, 0x02, 0x01, 0xbb];
    let bad_sps_idr = vec![0, 0, 0, 1, 0x42, 0x01, 0xff, 0, 0, 0, 1, 0x26, 0x01, 0xcc];
    let mut sd_idr = build_hevc_sps(0, 480, 640, None);
    sd_idr.extend_from_slice(&[0, 0, 0, 1, 0x26, 0x01, 0xdd]);

    let sd_idr_expected = sd_idr.clone();
    let sink2 = sink.clone();
    let (tracks, early_cache, start_attempts) = tokio::task::spawn_blocking(move || {
        let start_attempts = std::cell::Cell::new(0u32);
        let mut failing_starter = |_cfg: TranscodeConfig| -> Result<VideoTranscoder> {
            start_attempts.set(start_attempts.get() + 1);
            anyhow::bail!("simulated missing libx265")
        };

        // Oversized IDR + trailing P-frame + repeated oversized IDR fail closed without spawn storms.
        process_rx_video_frame_with(
            false,
            fmt,
            wire_frame(VideoWireCodec::H265, 1, hd_idr.clone()),
            &mut tracks,
            &mut early_cache,
            &kf_tx,
            None,
            &sink,
            &runtime,
            false,
            &mut failing_starter,
        );
        let mut p_frame = wire_frame(VideoWireCodec::H265, 2, hd_p);
        p_frame.is_keyframe = false;
        p_frame.has_codec_config = false;
        process_rx_video_frame_with(
            false,
            fmt,
            p_frame,
            &mut tracks,
            &mut early_cache,
            &kf_tx,
            None,
            &sink,
            &runtime,
            false,
            &mut failing_starter,
        );
        process_rx_video_frame_with(
            false,
            fmt,
            wire_frame(VideoWireCodec::H265, 3, hd_idr),
            &mut tracks,
            &mut early_cache,
            &kf_tx,
            None,
            &sink,
            &runtime,
            false,
            &mut failing_starter,
        );
        assert_eq!(start_attempts.get(), 1);

        // Unparseable SPS also fails closed.
        process_rx_video_frame_with(
            false,
            fmt,
            wire_frame(VideoWireCodec::H265, 4, bad_sps_idr),
            &mut tracks,
            &mut early_cache,
            &kf_tx,
            None,
            &sink,
            &runtime,
            false,
            &mut failing_starter,
        );
        assert_eq!(start_attempts.get(), 2);
        (tracks, early_cache, start_attempts.get())
    })
    .await
    .unwrap();

    // Nothing oversized was delivered.
    assert!(
        tokio::time::timeout(Duration::from_millis(80), media.frames.recv_delivery())
            .await
            .is_err()
    );

    // Once a fitting SD IDR arrives, zero-copy passthrough succeeds without spawning FFmpeg.
    let (kf_tx2, _kf_rx2) = mpsc::sync_channel(8);
    let runtime2 = tokio::runtime::Handle::current();
    let start_attempts_after = tokio::task::spawn_blocking(move || {
        let mut tracks = tracks;
        let mut early_cache = early_cache;
        let mut attempts = start_attempts;
        let mut failing_starter = |_cfg: TranscodeConfig| -> Result<VideoTranscoder> {
            attempts += 1;
            anyhow::bail!("simulated missing libx265")
        };
        process_rx_video_frame_with(
            false,
            fmt,
            wire_frame(VideoWireCodec::H265, 5, sd_idr),
            &mut tracks,
            &mut early_cache,
            &kf_tx2,
            None,
            &sink2,
            &runtime2,
            false,
            &mut failing_starter,
        );
        attempts
    })
    .await
    .unwrap();
    assert_eq!(start_attempts_after, 2);
    let (kind, rot, payload) = recv_next_video(&mut media).await;
    assert_eq!((kind, rot), (MediaPayloadKind::H265AnnexB, 90));
    assert_eq!(payload, sd_idr_expected);
}

#[tokio::test]
async fn passthrough_to_downscale_during_drop_hold_resets_recovery_state() {
    let (_svc, _client, _media, sink, fmt) = setup_direct_video_session(
        vec![CallVideoCodec::H265],
        Some(640),
        Some(480),
        CallVideoCodec::H265,
    )
    .await;
    let runtime = tokio::runtime::Handle::current();
    let t0 = Instant::now();
    let mut state = RxTrackBridge::new(1);

    // 1. Initialize in passthrough on an SD 480x640 keyframe.
    let mut sd_idr = build_hevc_sps(0, 480, 640, None);
    sd_idr.extend_from_slice(&[0, 0, 0, 1, 0x26, 0x01, 0x11]);
    let sd_frame = wire_frame(VideoWireCodec::H265, 1, sd_idr);
    assert!(!update_passthrough_bounds(
        VIDEO_RECEIVE_TRACK_BASE,
        &mut state,
        VideoCodec::H265,
        true,
        fmt,
        &sd_frame,
        None,
        &sink,
        &runtime,
    ));
    assert!(matches!(
        prepare_rx_video_frame_at(&mut state, VideoCodec::H265, true, &sd_frame, t0),
        RxFramePrep::Deliver { .. }
    ));
    assert!(state.decoder_initialized && state.started_keyframe);

    // 2. Packet loss puts passthrough into POST_DROP_IDR_HOLD (started_keyframe=false,
    //    decoder_initialized=true, drop_hold_since=Some).
    let mut dropped_p = wire_frame(VideoWireCodec::H265, 2, vec![0, 0, 0, 1, 0x02, 0x01, 0x22]);
    dropped_p.is_keyframe = false;
    dropped_p.has_codec_config = false;
    dropped_p.prior_frames_dropped = true;
    assert!(matches!(
        prepare_rx_video_frame_at(
            &mut state,
            VideoCodec::H265,
            true,
            &dropped_p,
            t0 + Duration::from_secs(1),
        ),
        RxFramePrep::DropRequestKeyframe { .. }
    ));
    assert!(
        !state.started_keyframe && state.decoder_initialized && state.drop_hold_since.is_some()
    );

    // 3. Non-keyframe carrying an oversized HD SPS enters downscale mode -> must reset
    //    decoder_initialized and drop_hold_since so a bare P-frame past POST_DROP_IDR_HOLD
    //    cannot trigger ResumeAfterHold and spawn FFmpeg without an IDR.
    let mut hd_sps_p = build_hevc_sps(0, 1088, 1920, Some((0, 4, 0, 0)));
    hd_sps_p.extend_from_slice(&[0, 0, 0, 1, 0x02, 0x01, 0x33]);
    let mut oversized_p = wire_frame(VideoWireCodec::H265, 3, hd_sps_p);
    oversized_p.is_keyframe = false;
    assert!(update_passthrough_bounds(
        VIDEO_RECEIVE_TRACK_BASE,
        &mut state,
        VideoCodec::H265,
        true,
        fmt,
        &oversized_p,
        None,
        &sink,
        &runtime,
    ));
    assert!(!state.decoder_initialized && state.drop_hold_since.is_none());

    let mut late_p = wire_frame(VideoWireCodec::H265, 4, vec![0, 0, 0, 1, 0x02, 0x01, 0x44]);
    late_p.is_keyframe = false;
    late_p.has_codec_config = false;
    assert!(matches!(
        prepare_rx_video_frame_at(
            &mut state,
            VideoCodec::H265,
            false,
            &late_p,
            t0 + POST_DROP_IDR_HOLD + Duration::from_secs(2),
        ),
        RxFramePrep::DropRequestKeyframe { .. }
    ));
}

#[test]
fn p2s_size_format_for_receive_matches_client_bounds() {
    let mk = |max_width: u16, max_height: u16| CallVideoFormat {
        codec: CallVideoCodec::H264,
        mode: CallVideoMode::Passthrough,
        max_width,
        max_height,
        max_fps: 24,
        bitrate_kbps: None,
        rotation_degrees: None,
    };
    assert_eq!(p2s_size_format_for_receive(None), P2S_MAX_SIZE_FORMAT_640);
    assert_eq!(
        p2s_size_format_for_receive(Some(mk(1920, 1080))),
        P2S_MAX_SIZE_FORMAT_1080
    );
    assert_eq!(
        p2s_size_format_for_receive(Some(mk(1280, 720))),
        P2S_MAX_SIZE_FORMAT_720
    );
    assert_eq!(
        p2s_size_format_for_receive(Some(mk(640, 480))),
        P2S_MAX_SIZE_FORMAT_640
    );
    assert_eq!(
        p2s_size_format_for_receive(Some(mk(480, 360))),
        P2S_MAX_SIZE_FORMAT_480
    );
}

#[tokio::test]
async fn passthrough_updates_wxcm_rotation_flags_mid_call_without_restarting() {
    let (_svc, _client, mut media, sink, fmt) = setup_direct_video_session(
        vec![CallVideoCodec::H265],
        Some(640),
        Some(480),
        CallVideoCodec::H265,
    )
    .await;
    let mut tracks = BTreeMap::new();
    tracks.insert(VIDEO_RECEIVE_TRACK_BASE, RxTrackBridge::new(1));
    let mut early_cache = EarlyConferenceFrameCache::new();
    let (kf_tx, kf_rx) = mpsc::sync_channel(8);
    let runtime = tokio::runtime::Handle::current();

    let mut sd_idr = build_hevc_sps(0, 480, 640, None);
    sd_idr.extend_from_slice(&[0, 0, 0, 1, 0x26, 0x01, 0xdd]);
    let sd_p = vec![0, 0, 0, 1, 0x02, 0x01, 0xee];

    let sequence: [(u32, u8, bool, u16); 5] = [
        (1, 1, true, 90),
        (2, 2, false, 0),
        (3, 3, false, 270),
        (4, 4, false, 180),
        (5, 1, false, 90),
    ];

    let start_attempts = tokio::task::spawn_blocking(move || {
        let mut attempts = 0u32;
        let mut failing_starter = |_cfg: TranscodeConfig| -> Result<VideoTranscoder> {
            attempts += 1;
            anyhow::bail!("unexpected transcoder start on orientation change")
        };
        for &(frame_index, orient, is_idr, _) in &sequence {
            let mut frame = wire_frame(
                VideoWireCodec::H265,
                frame_index,
                if is_idr { sd_idr.clone() } else { sd_p.clone() },
            );
            frame.orientation = orient;
            frame.is_keyframe = is_idr;
            frame.has_codec_config = is_idr;
            process_rx_video_frame_with(
                false,
                fmt,
                frame,
                &mut tracks,
                &mut early_cache,
                &kf_tx,
                None,
                &sink,
                &runtime,
                false,
                &mut failing_starter,
            );
        }
        attempts
    })
    .await
    .unwrap();

    assert_eq!(start_attempts, 0);
    assert!(kf_rx.try_recv().is_err());
    for &(_, _, _, expected_deg) in &sequence {
        let (kind, rot, _) = recv_next_video(&mut media).await;
        assert_eq!((kind, rot), (MediaPayloadKind::H265AnnexB, expected_deg));
    }
}
