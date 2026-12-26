use super::{
    worker::{read_decoded_mjpeg, LatestDecodedSlot, RotationQueue},
    *,
};
use crate::video::{desktop_video_capabilities, ReceiveVideo};
use std::{
    process::Command,
    sync::{mpsc, Arc, Mutex},
    thread,
};
use wechat_call_contracts::{
    call_types::{CallTrack, CallTrackDirection, CallVideoFormat, CallVideoMode},
    pcm_envelope::{
        encode_video, MediaHeader, MediaPayloadKind, WireMediaFrame, FLAG_KEYFRAME, FLAG_ROTATE_90,
    },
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
            rotation_degrees: None,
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
        let mut rx = ReceiveVideo::new_passthrough(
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
    let mut rx =
        ReceiveVideo::new_passthrough(vec![receive_track(65_538, 2, CallVideoCodec::H264)], None);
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
fn spawn_failure_retries_with_backoff_then_fails_permanently_without_kf_spam() {
    // A real non-executable file passes `find_ffmpeg`'s `is_file()` check and fails `Command::spawn()`.
    let not_executable = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let mut track = CompressedRxTrack::new(1, CallVideoCodec::H264);
    let mut now = Instant::now();
    let idr = [
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let p_frame = [0, 0, 0, 1, 0x41, 0x9a, 0x01, 0x02];

    // First spawn error is treated as transient and backs off rather than latching permanently.
    assert_eq!(
        track.push_frame(65_538, Some(&not_executable), FLAG_KEYFRAME, 0, &idr, now),
        PushOutcome::Accepted {
            request_keyframe: true
        }
    );
    assert!(!track.spawn_failed);
    assert_eq!(track.consecutive_crashes, 1);

    // Inside CRASH_RESTART_BACKOFF, another IDR does not consume an attempt.
    assert_eq!(
        track.push_frame(
            65_538,
            Some(&not_executable),
            FLAG_KEYFRAME,
            0,
            &idr,
            now + Duration::from_millis(100),
        ),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert_eq!(track.consecutive_crashes, 1);

    // Exhausting MAX_CONSECUTIVE_CRASHES transitions to permanent failure.
    for attempt in 2..=MAX_CONSECUTIVE_CRASHES {
        now += Duration::from_secs(2);
        let outcome = track.push_frame(65_538, Some(&not_executable), FLAG_KEYFRAME, 0, &idr, now);
        if attempt < MAX_CONSECUTIVE_CRASHES {
            assert_eq!(
                outcome,
                PushOutcome::Accepted {
                    request_keyframe: true
                }
            );
            assert!(!track.spawn_failed);
        } else {
            assert_eq!(outcome, PushOutcome::PermanentlyFailed);
            assert!(track.spawn_failed);
        }
    }

    // Later P-frames return PermanentlyFailed and never spam keyframe requests.
    assert_eq!(
        track.push_frame(
            65_538,
            Some(&not_executable),
            0,
            0,
            &p_frame,
            now + Duration::from_secs(5),
        ),
        PushOutcome::PermanentlyFailed
    );
    assert!(!track.check_stalled(65_538, now + Duration::from_secs(10)));

    // Pool returns false once a track has permanently failed.
    let mut pool = CompressedRxPool::new(Some(not_executable));
    pool.tracks.insert(65_538, track);
    assert!(!pool.push_frame(65_538, 1, CallVideoCodec::H264, 0, 0, &p_frame));
    assert!(pool.take_keyframe_requests().is_empty());
}

#[cfg(unix)]
#[test]
fn sps_change_inside_restart_cooldown_stashes_idr_and_replays_after_cooldown() {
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
    let idr_d = [
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x33, 0, 0, 0, 1, 0x68, 0xf0, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let p_frame = [0, 0, 0, 1, 0x41, 0x9a, 0x01];

    // Initial worker starts on SPS A, then immediately restarts onto SPS B (no prior restart).
    assert_eq!(
        track.push_frame(65_538, Some(&sleeper.bin), FLAG_KEYFRAME, 0, &idr_a, t0),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert_eq!(
        track.worker.as_ref().and_then(|w| w.initial_sps.as_deref()),
        Some(&[0x67, 0x42, 0x00, 0x1e][..])
    );
    assert_eq!(
        track.push_frame(
            65_538,
            Some(&sleeper.bin),
            FLAG_KEYFRAME,
            0,
            &idr_b,
            t0 + Duration::from_millis(50),
        ),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert_eq!(
        track.worker.as_ref().and_then(|w| w.initial_sps.as_deref()),
        Some(&[0x67, 0x64, 0x00, 0x28][..])
    );

    // Second SPS change (SPS C) inside the 1s cooldown stashes the IDR and holds mismatched
    // SPS-C P-frames out of the SPS-B worker.
    let pushed_before = track.frames_pushed_since_output;
    assert_eq!(
        track.push_frame(
            65_538,
            Some(&sleeper.bin),
            FLAG_KEYFRAME,
            90,
            &idr_c,
            t0 + Duration::from_millis(200),
        ),
        PushOutcome::Accepted {
            request_keyframe: true
        }
    );
    assert!(!track.started_keyframe);
    assert!(track.pending_sps_idr.is_some());
    assert_eq!(
        track.push_frame(
            65_538,
            Some(&sleeper.bin),
            0,
            90,
            &p_frame,
            t0 + Duration::from_millis(300),
        ),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert_eq!(track.frames_pushed_since_output, pushed_before);

    // Once cooldown expires, even a P-frame replays the stashed SPS-C IDR automatically without
    // waiting for the peer to emit another IDR.
    assert_eq!(
        track.push_frame(
            65_538,
            Some(&sleeper.bin),
            0,
            90,
            &p_frame,
            t0 + Duration::from_millis(1_300),
        ),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert!(track.started_keyframe);
    assert!(track.pending_sps_idr.is_none());
    assert_eq!(
        track.worker.as_ref().and_then(|w| w.initial_sps.as_deref()),
        Some(&[0x67, 0x64, 0x00, 0x32][..])
    );
    assert_eq!(track.frames_pushed_since_output, 2);

    // If another SPS change (SPS B) is stashed inside cooldown and a fresher IDR (SPS D) arrives
    // after cooldown expires, the fresher IDR supersedes the stale stashed IDR directly.
    assert_eq!(
        track.push_frame(
            65_538,
            Some(&sleeper.bin),
            FLAG_KEYFRAME,
            0,
            &idr_b,
            t0 + Duration::from_millis(1_500),
        ),
        PushOutcome::Accepted {
            request_keyframe: true
        }
    );
    assert!(track.pending_sps_idr.is_some());
    assert_eq!(
        track.push_frame(
            65_538,
            Some(&sleeper.bin),
            FLAG_KEYFRAME,
            180,
            &idr_d,
            t0 + Duration::from_millis(2_500),
        ),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert!(track.pending_sps_idr.is_none());
    assert_eq!(
        track.worker.as_ref().and_then(|w| w.initial_sps.as_deref()),
        Some(&[0x67, 0x64, 0x00, 0x33][..])
    );
}

#[test]
fn post_drop_hold_resumes_p_frames_after_timeout_with_background_keyframe_requests() {
    let mut track = CompressedRxTrack::new(1, CallVideoCodec::H264);
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(1);
    let latest = Arc::new(LatestDecodedSlot::new());
    track.worker = Some(FfmpegDecodeWorker {
        initial_sps: Some(vec![0x67, 0x64, 0x00, 0x1e]),
        input_tx: Some(tx),
        rotations: Arc::new(Mutex::new(RotationQueue::new())),
        latest: latest.clone(),
        child: None,
        writer: None,
        reader: None,
        stderr_reader: None,
        stderr_buf: Arc::new(Mutex::new(Vec::new())),
    });

    let t0 = Instant::now();
    let idr = [
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let p_frame = [0, 0, 0, 1, 0x41, 0x9a, 0x01, 0x02];

    // Push initial IDR, leave it in the 1-slot queue so the next P-frame hits TrySendError::Full.
    assert_eq!(
        track.push_frame(65_538, None, FLAG_KEYFRAME, 0, &idr, t0),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert!(track.decoder_initialized);

    let t_drop = t0 + Duration::from_millis(500);
    assert_eq!(
        track.push_frame(65_538, None, 0, 0, &p_frame, t_drop),
        PushOutcome::Accepted {
            request_keyframe: true
        }
    );
    assert!(!track.started_keyframe);
    assert_eq!(track.drop_hold_since, Some(t_drop));

    // Worker drains the queued IDR and emits output so it is healthy (not stalled).
    assert!(rx.try_recv().is_ok());
    latest.publish(vec![0xff, 0xd8, 0xff, 0xd9], 0);
    assert!(track.poll_decoded().is_some());

    // Before POST_DROP_IDR_HOLD elapses, P-frames are held.
    assert_eq!(
        track.push_frame(
            65_538,
            None,
            0,
            0,
            &p_frame,
            t_drop + Duration::from_millis(2_000),
        ),
        PushOutcome::Accepted {
            request_keyframe: true
        }
    );
    assert!(rx.try_recv().is_err());

    // Once POST_DROP_IDR_HOLD elapses, P-frames resume and trigger background keyframe requests.
    let t_resume = t_drop + POST_DROP_IDR_HOLD + Duration::from_millis(50);
    assert_eq!(
        track.push_frame(65_538, None, 0, 0, &p_frame, t_resume),
        PushOutcome::Accepted {
            request_keyframe: true
        }
    );
    assert!(track.started_keyframe);
    assert!(track.awaiting_idr_after_resume);
    assert!(rx.try_recv().is_ok());

    // Within RESUMED_BACKGROUND_IREQ_INTERVAL, P-frames flow without extra keyframe requests.
    assert_eq!(
        track.push_frame(
            65_538,
            None,
            0,
            0,
            &p_frame,
            t_resume + Duration::from_millis(500),
        ),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert!(rx.try_recv().is_ok());

    // After RESUMED_BACKGROUND_IREQ_INTERVAL, another background keyframe request fires.
    assert_eq!(
        track.push_frame(
            65_538,
            None,
            0,
            0,
            &p_frame,
            t_resume + RESUMED_BACKGROUND_IREQ_INTERVAL + Duration::from_millis(50),
        ),
        PushOutcome::Accepted {
            request_keyframe: true
        }
    );
    assert!(rx.try_recv().is_ok());

    // Next IDR clears awaiting_idr_after_resume.
    assert_eq!(
        track.push_frame(
            65_538,
            None,
            FLAG_KEYFRAME,
            0,
            &idr,
            t_resume + Duration::from_secs(4),
        ),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert!(!track.awaiting_idr_after_resume);
    assert!(rx.try_recv().is_ok());
}

#[test]
fn decoded_frames_preserve_fifo_rotation_and_ignore_gated_frames() {
    let mut track = CompressedRxTrack::new(1, CallVideoCodec::H264);
    let (tx, _rx) = mpsc::sync_channel::<Vec<u8>>(4);
    let rotations = Arc::new(Mutex::new(RotationQueue::new()));
    let latest = Arc::new(LatestDecodedSlot::new());
    track.worker = Some(FfmpegDecodeWorker {
        initial_sps: Some(vec![0x67, 0x64, 0x00, 0x1e]),
        input_tx: Some(tx),
        rotations: rotations.clone(),
        latest: latest.clone(),
        child: None,
        writer: None,
        reader: None,
        stderr_reader: None,
        stderr_buf: Arc::new(Mutex::new(Vec::new())),
    });

    let t0 = Instant::now();
    let idr = [
        0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88,
    ];
    let p_frame = [0, 0, 0, 1, 0x41, 0x9a, 0x01, 0x02];

    // Gated pre-keyframe P-frame with rotation 270 must NOT enter the rotation FIFO.
    assert_eq!(
        track.push_frame(65_538, None, 0, 270, &p_frame, t0),
        PushOutcome::Accepted {
            request_keyframe: true
        }
    );
    // Push two real frames with rotations 0 then 90.
    assert_eq!(
        track.push_frame(
            65_538,
            None,
            FLAG_KEYFRAME,
            0,
            &idr,
            t0 + Duration::from_millis(10)
        ),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );
    assert_eq!(
        track.push_frame(
            65_538,
            None,
            0,
            90,
            &p_frame,
            t0 + Duration::from_millis(50)
        ),
        PushOutcome::Accepted {
            request_keyframe: false
        }
    );

    // Feed two synthetic MJPEG frames one by one; each must receive its own FIFO rotation.
    let jpeg1 = [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x03, 0x01, 0xff, 0xd9];
    let jpeg2 = [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x03, 0x02, 0xff, 0xd9];
    read_decoded_mjpeg(&jpeg1[..], &rotations, &latest);
    assert_eq!(latest.take(), Some((jpeg1.to_vec(), 0)));
    read_decoded_mjpeg(&jpeg2[..], &rotations, &latest);
    assert_eq!(latest.take(), Some((jpeg2.to_vec(), 90)));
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
        rotations: Arc::new(Mutex::new(RotationQueue::new())),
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
        let _ = track.push_frame(65_538, None, FLAG_KEYFRAME, 0, &idr, at);
    }
    assert!(
        track.worker.is_none(),
        "sustained TrySendError::Full past MIN_STALL_ELAPSED must reset the wedged worker"
    );
}

/// Wait for the decoder process to exit and for its writer thread, which notices
/// only on its next write, to end. The next push then reports the crash.
#[cfg(unix)]
fn wait_until_crash_is_visible(worker: &mut FfmpegDecodeWorker) {
    worker.child.as_mut().unwrap().wait().unwrap();
    // Keep writing: a child that another test just forked can briefly hold the
    // pipe open, so that one write succeeds.
    let writer = worker.writer.take().unwrap();
    while !writer.is_finished() {
        let _ = worker.input_tx.as_ref().unwrap().try_send(vec![0]);
        thread::sleep(Duration::from_millis(1));
    }
    writer.join().unwrap();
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
        let _ = track.push_frame(65_538, Some(&crasher.bin), FLAG_KEYFRAME, 0, &idr, now);
        if let Some(worker) = track.worker.as_mut() {
            wait_until_crash_is_visible(worker);
        }
        now += Duration::from_secs(2);
        if track.spawn_failed {
            break;
        }
    }
    assert!(track.spawn_failed);
    assert_eq!(
        track.push_frame(
            65_538,
            Some(&crasher.bin),
            0,
            0,
            &[0, 0, 0, 1, 0x41, 0x9a],
            now + Duration::from_secs(5),
        ),
        PushOutcome::PermanentlyFailed
    );
}
