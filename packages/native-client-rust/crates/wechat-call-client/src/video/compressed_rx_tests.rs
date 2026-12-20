use super::*;
use crate::video::{desktop_video_capabilities, ReceiveVideo};
use wechat_call_contracts::{
    call_types::{CallTrack, CallTrackDirection, CallVideoFormat, CallVideoMode},
    pcm_envelope::{encode_video, MediaHeader, MediaPayloadKind, WireMediaFrame, FLAG_ROTATE_90},
};

fn receive_track(id: u32, generation: u32, codec: CallVideoCodec) -> CallTrack {
    CallTrack::Video {
        id,
        generation,
        direction: CallTrackDirection::Receive,
        format: CallVideoFormat {
            codec,
            mode: CallVideoMode::Passthrough,
            max_width: 1920,
            max_height: 1080,
            max_fps: 24,
            bitrate_kbps: None,
        },
        participant_id: Some("peer-1".into()),
        active: true,
    }
}

fn encode_synthetic_annexb(
    ffmpeg: &Path,
    codec: CallVideoCodec,
    width: u16,
    height: u16,
    frames: u32,
) -> Option<Vec<u8>> {
    let (enc, fmt) = match codec {
        CallVideoCodec::H264 => ("libx264", "h264"),
        CallVideoCodec::H265 => ("libx265", "hevc"),
        CallVideoCodec::Jpeg => return None,
    };
    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        &format!("testsrc2=size={width}x{height}:rate=24"),
        "-frames:v",
        &frames.to_string(),
        "-pix_fmt",
        "yuv420p",
        "-c:v",
        enc,
    ]);
    if codec == CallVideoCodec::H264 {
        cmd.args(["-preset", "ultrafast", "-tune", "zerolatency", "-bf", "0"]);
    } else {
        cmd.args([
            "-preset",
            "ultrafast",
            "-tune",
            "zerolatency",
            "-x265-params",
            "bframes=0:repeat-headers=1:log-level=error",
        ]);
    }
    cmd.args(["-f", fmt, "pipe:1"]);
    let out = cmd.output().ok()?;
    out.status.success().then_some(out.stdout)
}

#[test]
fn compressed_rx_decodes_hd_h264_and_h265_to_full_resolution_jpeg_and_handles_size_change() {
    let Some(ffmpeg) = find_ffmpeg(None) else {
        return;
    };
    let caps = super::super::probe_ffmpeg_capabilities(Some(&ffmpeg));
    if !caps.jpeg_encode {
        return;
    }

    for (codec, can_enc, can_dec, kind) in [
        (
            CallVideoCodec::H264,
            caps.h264_encode,
            caps.h264_decode,
            MediaPayloadKind::H264AnnexB,
        ),
        (
            CallVideoCodec::H265,
            caps.h265_encode,
            caps.h265_decode,
            MediaPayloadKind::H265AnnexB,
        ),
    ] {
        if !can_enc || !can_dec {
            continue;
        }
        let Some(hd_annexb) = encode_synthetic_annexb(&ffmpeg, codec, 1280, 720, 2) else {
            continue;
        };
        let mut rx = ReceiveVideo::new_passthrough_with_ffmpeg(
            vec![receive_track(65_538, 1, codec)],
            Some(ffmpeg.clone()),
        );
        let wire = encode_video(
            kind,
            FLAG_KEYFRAME | FLAG_ROTATE_90,
            MediaHeader {
                track_id: 65_538,
                generation: 1,
                sequence: 0,
                timestamp_micros: 0,
            },
            &hd_annexb,
        )
        .unwrap();
        let decoded_wire = WireMediaFrame::decode(&wire).unwrap();
        assert!(rx.binary_frame(&decoded_wire));

        let deadline = Instant::now() + Duration::from_secs(5);
        let frame = loop {
            if let Some(frame) = rx.drain_raw_frames().into_iter().next() {
                break frame;
            }
            assert!(Instant::now() < deadline, "timed out decoding {codec:?} HD");
            thread::sleep(Duration::from_millis(15));
        };
        assert_eq!(frame.track_id, 65_538);
        assert_eq!(frame.generation, 1);
        assert_eq!(frame.rotation_degrees, 90);
        assert_eq!(frame.participant_id.as_deref(), Some("peer-1"));
        let img = image::load_from_memory(&frame.jpeg).expect("valid decoded JPEG");
        assert_eq!((img.width(), img.height()), (1280, 720), "{codec:?}");
    }

    // Verify SPS resolution change (320x180 -> 1280x720) restarts the local decoder cleanly.
    if caps.h264_encode && caps.h264_decode {
        let sd = encode_synthetic_annexb(&ffmpeg, CallVideoCodec::H264, 320, 180, 1).unwrap();
        let hd = encode_synthetic_annexb(&ffmpeg, CallVideoCodec::H264, 1280, 720, 1).unwrap();
        let mut pool = CompressedRxPool::new(Some(ffmpeg.clone()));
        assert!(pool.push_frame(65_538, 1, CallVideoCodec::H264, FLAG_KEYFRAME, 0, &sd));
        let deadline = Instant::now() + Duration::from_secs(5);
        let first = loop {
            if let Some(frame) = pool.poll_ready().into_iter().next() {
                break frame;
            }
            assert!(Instant::now() < deadline, "timed out on initial 320x180");
            thread::sleep(Duration::from_millis(15));
        };
        let img1 = image::load_from_memory(&first.jpeg).unwrap();
        assert_eq!((img1.width(), img1.height()), (320, 180));

        // Clear cooldown timestamp to simulate >1s elapsed, then feed a 1280x720 keyframe.
        pool.tracks.get_mut(&65_538).unwrap().last_restart = None;
        assert!(pool.push_frame(65_538, 1, CallVideoCodec::H264, FLAG_KEYFRAME, 0, &hd));
        let deadline = Instant::now() + Duration::from_secs(5);
        let second = loop {
            if let Some(frame) = pool.poll_ready().into_iter().next() {
                break frame;
            }
            assert!(Instant::now() < deadline, "timed out on upgraded 1280x720");
            thread::sleep(Duration::from_millis(15));
        };
        let img2 = image::load_from_memory(&second.jpeg).unwrap();
        assert_eq!((img2.width(), img2.height()), (1280, 720));
    }
}

#[test]
fn compressed_rx_drops_pre_keyframe_p_frames_and_requests_keyframe() {
    let mut rx = ReceiveVideo::new_passthrough_with_ffmpeg(
        vec![receive_track(65_538, 2, CallVideoCodec::H264)],
        None,
    );
    // Stale generation is ignored without requesting a keyframe.
    let stale = encode_video(
        MediaPayloadKind::H264AnnexB,
        0,
        MediaHeader {
            track_id: 65_538,
            generation: 1,
            sequence: 0,
            timestamp_micros: 0,
        },
        &[0, 0, 0, 1, 0x41, 0x9a, 0x01],
    )
    .unwrap();
    assert!(!rx.binary_frame(&WireMediaFrame::decode(&stale).unwrap()));
    assert!(rx.take_keyframe_requests().is_empty());

    // Current-generation P-frame before any keyframe triggers a keyframe request.
    let p_frame = encode_video(
        MediaPayloadKind::H264AnnexB,
        0,
        MediaHeader {
            track_id: 65_538,
            generation: 2,
            sequence: 1,
            timestamp_micros: 40_000,
        },
        &[0, 0, 0, 1, 0x41, 0x9a, 0x01, 0x02],
    )
    .unwrap();
    assert!(rx.binary_frame(&WireMediaFrame::decode(&p_frame).unwrap()));
    assert_eq!(rx.take_keyframe_requests(), vec![65_538]);
    assert!(rx.drain_raw_frames().is_empty());
}

#[cfg(unix)]
#[test]
fn desktop_video_capabilities_prefers_compressed_decoders_with_jpeg_fallback() {
    let full = crate::video::tests::TempFakeFfmpeg::new(
        "desktop-dec-full",
        r#"#!/bin/sh
case "$*" in
  *"-encoders"*) printf ' V..... libx265\n V..... libx264\n V..... mjpeg\n' ;;
  *"-decoders"*) printf ' V..... hevc\n V..... h264\n' ;;
esac
exit 0
"#,
    );
    let caps = desktop_video_capabilities(true, Some(&full.bin)).unwrap();
    assert_eq!(
        caps.receive_codecs,
        vec![
            CallVideoCodec::H265,
            CallVideoCodec::H264,
            CallVideoCodec::Jpeg
        ]
    );

    let h264_only = crate::video::tests::TempFakeFfmpeg::new(
        "desktop-dec-h264",
        r#"#!/bin/sh
case "$*" in
  *"-encoders"*) printf ' V..... libx264\n V..... mjpeg\n' ;;
  *"-decoders"*) printf ' V..... h264\n' ;;
esac
exit 0
"#,
    );
    let caps_h264 = desktop_video_capabilities(true, Some(&h264_only.bin)).unwrap();
    assert_eq!(
        caps_h264.receive_codecs,
        vec![CallVideoCodec::H264, CallVideoCodec::Jpeg]
    );

    let no_mjpeg = crate::video::tests::TempFakeFfmpeg::new(
        "desktop-dec-nomjpeg",
        r#"#!/bin/sh
case "$*" in
  *"-encoders"*) printf ' V..... libx264\n' ;;
  *"-decoders"*) printf ' V..... hevc\n V..... h264\n' ;;
esac
exit 0
"#,
    );
    let caps_fallback = desktop_video_capabilities(true, Some(&no_mjpeg.bin)).unwrap();
    assert_eq!(caps_fallback.receive_codecs, vec![CallVideoCodec::Jpeg]);
}

#[test]
fn spawn_failure_stops_requesting_keyframes_on_subsequent_frames() {
    // A real non-executable file passes `find_ffmpeg`'s `is_file()` check and fails `Command::spawn()`.
    let not_executable = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let mut track = CompressedRxTrack::new(1, CallVideoCodec::H264);
    let now = Instant::now();
    let idr = [
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let p_frame = [0, 0, 0, 1, 0x41, 0x9a, 0x01, 0x02];

    assert!(!track.push_frame(65_538, Some(&not_executable), FLAG_KEYFRAME, &idr, now));
    assert!(track.spawn_failed);
    // Later P-frames past the keyframe cooldown must never spam keyframe requests.
    assert!(!track.push_frame(
        65_538,
        Some(&not_executable),
        0,
        &p_frame,
        now + Duration::from_secs(5),
    ));
    assert!(!track.check_stalled(65_538, now + Duration::from_secs(10)));
}

#[cfg(unix)]
#[test]
fn sps_change_inside_restart_cooldown_holds_p_frames_and_restarts_after_cooldown() {
    let sleeper =
        crate::video::tests::TempFakeFfmpeg::new("rx-sps-cooldown", "#!/bin/sh\ncat >/dev/null\n");
    let mut track = CompressedRxTrack::new(1, CallVideoCodec::H264);
    let t0 = Instant::now();
    let idr_a = [
        0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let idr_b = [
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let idr_c = [
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x32, 0, 0, 0, 1, 0x68, 0xef, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let p_frame = [0, 0, 0, 1, 0x41, 0x9a, 0x01];

    // Initial worker starts on SPS A, then immediately restarts onto SPS B (no prior restart).
    assert!(!track.push_frame(65_538, Some(&sleeper.bin), FLAG_KEYFRAME, &idr_a, t0));
    assert_eq!(
        track.worker.as_ref().and_then(|w| w.initial_sps.as_deref()),
        Some(&[0x67, 0x42, 0x00, 0x1e][..])
    );
    assert!(!track.push_frame(
        65_538,
        Some(&sleeper.bin),
        FLAG_KEYFRAME,
        &idr_b,
        t0 + Duration::from_millis(50),
    ));
    assert_eq!(
        track.worker.as_ref().and_then(|w| w.initial_sps.as_deref()),
        Some(&[0x67, 0x64, 0x00, 0x28][..])
    );

    // Second SPS change (SPS C) inside the 1s cooldown drops the IDR and clears started_keyframe
    // so mismatched SPS-C P-frames are not pushed into the SPS-B worker.
    let pushed_before = track.frames_pushed_since_output;
    assert!(track.push_frame(
        65_538,
        Some(&sleeper.bin),
        FLAG_KEYFRAME,
        &idr_c,
        t0 + Duration::from_millis(200),
    ));
    assert!(!track.started_keyframe);
    assert!(!track.push_frame(
        65_538,
        Some(&sleeper.bin),
        0,
        &p_frame,
        t0 + Duration::from_millis(300),
    ));
    assert_eq!(track.frames_pushed_since_output, pushed_before);

    // Once cooldown expires, the recovery SPS-C IDR restarts the worker cleanly.
    assert!(!track.push_frame(
        65_538,
        Some(&sleeper.bin),
        FLAG_KEYFRAME,
        &idr_c,
        t0 + Duration::from_millis(1_300),
    ));
    assert!(track.started_keyframe);
    assert_eq!(
        track.worker.as_ref().and_then(|w| w.initial_sps.as_deref()),
        Some(&[0x67, 0x64, 0x00, 0x32][..])
    );
}

#[cfg(unix)]
#[test]
fn stalled_full_queue_resets_worker_instead_of_wedging() {
    let mut track = CompressedRxTrack::new(1, CallVideoCodec::H264);
    let (tx, _rx) = mpsc::sync_channel::<Vec<u8>>(1);
    tx.try_send(vec![1]).unwrap();
    track.worker = Some(FfmpegDecodeWorker {
        initial_sps: Some(vec![0x67, 0x64, 0x00, 0x1e]),
        input_tx: Some(tx),
        latest: Arc::new(LatestDecodedSlot::new()),
        child: None,
        writer: None,
        reader: None,
        stderr_reader: None,
        stderr_buf: Arc::new(Mutex::new(Vec::new())),
    });
    track.started_keyframe = true;
    let t0 = Instant::now();
    let idr = [
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
    ];
    for step in 0..MAX_STALLED_FULL_DROPS {
        let at = t0 + Duration::from_millis(u64::from(step) * 800);
        let _ = track.push_frame(65_538, None, FLAG_KEYFRAME, &idr, at);
    }
    assert!(
        track.worker.is_none(),
        "sustained TrySendError::Full past MIN_STALL_ELAPSED must reset the wedged worker"
    );
}

#[cfg(unix)]
#[test]
fn immediate_crash_loop_caps_restarts_and_stops_keyframe_requests() {
    let crasher = crate::video::tests::TempFakeFfmpeg::new(
        "rx-crasher",
        "#!/bin/sh\necho 'decoder unsupported' >&2\nexit 1\n",
    );
    let mut track = CompressedRxTrack::new(1, CallVideoCodec::H264);
    let idr = [
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let mut now = Instant::now();
    for _ in 0..(MAX_CONSECUTIVE_CRASHES * 3) {
        let _ = track.push_frame(65_538, Some(&crasher.bin), FLAG_KEYFRAME, &idr, now);
        // Wait briefly so the tiny shell script exits and closes stdin before the next push.
        thread::sleep(Duration::from_millis(35));
        now += Duration::from_secs(2);
        if track.spawn_failed {
            break;
        }
    }
    assert!(track.spawn_failed);
    assert!(!track.push_frame(
        65_538,
        Some(&crasher.bin),
        0,
        &[0, 0, 0, 1, 0x41, 0x9a],
        now + Duration::from_secs(5),
    ));
}
