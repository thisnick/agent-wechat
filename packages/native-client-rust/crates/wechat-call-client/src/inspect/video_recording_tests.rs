use super::super::CallRecorder;
use super::*;
use crate::video::probe_ffmpeg_capabilities;
use std::{cell::Cell, io::Cursor};

fn default_budget() -> FinishBudget {
    FinishBudget::default_from(Instant::now())
}

fn run(start_frame: u64, end_frame: u64, rotation_degrees: u16) -> RotationRun {
    RotationRun {
        start_frame,
        end_frame,
        rotation_degrees,
    }
}

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn normalize_rotation_and_display_rotation_cover_quarter_turns() {
    assert_eq!(normalize_rotation(0), 0);
    assert_eq!(normalize_rotation(90), 90);
    assert_eq!(normalize_rotation(180), 180);
    assert_eq!(normalize_rotation(270), 270);
    assert_eq!(normalize_rotation(360), 0);
    assert_eq!(normalize_rotation(450), 90);
    assert_eq!(normalize_rotation(45), 0);

    assert_eq!(display_rotation_ccw(0), None);
    assert_eq!(display_rotation_ccw(90), Some(-90));
    assert_eq!(display_rotation_ccw(180), Some(180));
    assert_eq!(display_rotation_ccw(270), Some(90));
}

#[test]
fn plan_video_export_uses_copy_for_constant_h264_and_timestamp_overlay_for_mixed() {
    assert_eq!(
        plan_video_export(CallVideoCodec::H264, &[run(0, 29, 0)], 1000, None, false),
        VideoExportPlan::Copy {
            display_rotation_ccw: None,
        }
    );
    assert_eq!(
        plan_video_export(CallVideoCodec::H265, &[run(0, 29, 90)], 1000, None, false),
        VideoExportPlan::Copy {
            display_rotation_ccw: Some(-90),
        }
    );
    assert_eq!(
        plan_video_export(CallVideoCodec::Jpeg, &[run(0, 29, 0)], 1000, None, false),
        VideoExportPlan::SimpleTranscode { vf: None }
    );
    assert_eq!(
        plan_video_export(
            CallVideoCodec::Jpeg,
            &[run(0, 29, 90)],
            1000,
            Some((96, 160)),
            false
        ),
        VideoExportPlan::SimpleTranscode {
            vf: Some(
                "transpose=1,scale=w=96:h=160:force_original_aspect_ratio=decrease:\
                 force_divisible_by=2,pad=w=96:h=160:x=(ow-iw)/2:y=(oh-ih)/2:color=black"
                    .to_string(),
            ),
        }
    );

    let same_aspect = plan_video_export(
        CallVideoCodec::H264,
        &[run(0, 9, 0), run(10, 10, 180)],
        1000,
        Some((320, 192)),
        false,
    );
    let VideoExportPlan::FilterComplex { graph } = same_aspect else {
        panic!("expected FilterComplex for 0/180 mix");
    };
    assert!(graph.contains("w=320:h=192"), "graph: {graph}");
    assert!(
        graph.contains("enable='between(t,0.950000,1.050000)'"),
        "graph: {graph}"
    );
    assert!(
        !graph.contains("between(n,"),
        "must key by timestamp t, not n: {graph}"
    );

    let mixed_aspect = plan_video_export(
        CallVideoCodec::H264,
        &[run(0, 9, 90), run(10, 19, 0), run(20, 29, 90)],
        1000,
        None,
        false,
    );
    let VideoExportPlan::FilterComplex { graph } = mixed_aspect else {
        panic!("expected FilterComplex for 90/0 mix");
    };
    assert!(
        graph.contains("ceil(max(iw\\,ih)/2)*2"),
        "expected square fallback pad when canvas unknown: {graph}"
    );
    // 90° has two runs and 0° has one, so 90° should be the base layer.
    assert!(
        graph.contains("[p90][p0]overlay=0:0:enable='between(t,0.950000,1.950000)'[out]"),
        "graph: {graph}"
    );
}

#[test]
fn has_vcl_slice_handles_oob_config_and_zero_frame_finish_removes_empty_file() {
    let h264_sps_pps = [0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xce];
    assert!(!has_vcl_slice(CallVideoCodec::H264, &h264_sps_pps));
    let h264_idr = [0, 0, 0, 1, 0x65, 0x88, 0x84];
    assert!(has_vcl_slice(CallVideoCodec::H264, &h264_idr));
    let h264_pframe = [0, 0, 0, 1, 0x41, 0x9a, 0x22];
    assert!(has_vcl_slice(CallVideoCodec::H264, &h264_pframe));

    let hevc_vps_sps = [0, 0, 0, 1, 0x40, 0x01, 0, 0, 0, 1, 0x42, 0x01];
    assert!(!has_vcl_slice(CallVideoCodec::H265, &hevc_vps_sps));
    let hevc_idr = [0, 0, 0, 1, 0x26, 0x01, 0xaf];
    assert!(has_vcl_slice(CallVideoCodec::H265, &hevc_idr));

    // A separate parameter-set packet followed by a bare IDR works even without external config.
    let dir = temp_dir("wx-rec-oob-cfg");
    let mut writer = RawVideoWriter::create(&dir, "oob", CallVideoCodec::H264).unwrap();
    assert!(!writer
        .write_frame(RecordedVideoFrame {
            codec: CallVideoCodec::H264,
            bytes: &h264_sps_pps,
            flags: 0,
            rotation_degrees: 90,
            codec_config: None,
        })
        .unwrap());
    assert!(!writer.has_frames());
    assert!(writer
        .write_frame(RecordedVideoFrame {
            codec: CallVideoCodec::H264,
            bytes: &h264_idr,
            flags: 0,
            rotation_degrees: 90,
            codec_config: None,
        })
        .unwrap());
    assert!(writer.has_frames());
    assert_eq!(writer.frames, 1);
    assert_eq!(writer.rotation_runs, vec![run(0, 0, 90)]);
    drop(writer);
    let mut expected = h264_sps_pps.to_vec();
    expected.extend_from_slice(&h264_idr);
    assert_eq!(fs::read(dir.join("oob.h264")).unwrap(), expected);

    // If only P-frames arrive before finish(), the empty raw file is removed and omitted.
    let mut empty = RawVideoWriter::create(&dir, "no-idr", CallVideoCodec::H264).unwrap();
    assert!(!empty
        .write_frame(RecordedVideoFrame {
            codec: CallVideoCodec::H264,
            bytes: &h264_pframe,
            flags: 0,
            rotation_degrees: 90,
            codec_config: Some(&h264_sps_pps),
        })
        .unwrap());
    assert_eq!(empty.finish(&default_budget()).unwrap(), None);
    assert!(!dir.join("no-idr.h264").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// Split an Annex-B byte stream into slices starting at each 3- or 4-byte start code.
fn split_annexb_nals(stream: &[u8]) -> Vec<(&[u8], usize)> {
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i + 3 <= stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 {
            if stream[i + 2] == 1 {
                starts.push((i, 3));
                i += 3;
                continue;
            }
            if i + 4 <= stream.len() && stream[i + 2] == 0 && stream[i + 3] == 1 {
                starts.push((i, 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    starts
        .iter()
        .enumerate()
        .map(|(idx, &(start, sc_len))| {
            let end = starts.get(idx + 1).map_or(stream.len(), |&(s, _)| s);
            (&stream[start..end], sc_len)
        })
        .collect()
}

/// Split an Annex-B H.264 stream produced by FFmpeg into one access unit per frame.
fn split_h264_access_units(stream: &[u8]) -> Vec<Vec<u8>> {
    let mut units = Vec::new();
    let mut current = Vec::new();
    let mut current_has_vcl = false;
    for (nal, sc_len) in split_annexb_nals(stream) {
        let nal_type = nal.get(sc_len).map_or(0, |b| b & 0x1f);
        let is_vcl = matches!(nal_type, 1..=5);
        let starts_new_au = current_has_vcl && (is_vcl || matches!(nal_type, 6..=9));
        if starts_new_au {
            units.push(std::mem::take(&mut current));
            current_has_vcl = false;
        }
        current.extend_from_slice(nal);
        if is_vcl {
            current_has_vcl = true;
        }
    }
    if !current.is_empty() {
        units.push(current);
    }
    units
}

fn decode_mp4_rgb_frames(ffmpeg: &Path, mp4: &Path) -> (u32, u32, Vec<Vec<u8>>) {
    let probe = Command::new(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(mp4)
        .args([
            "-frames:v",
            "1",
            "-c:v",
            "png",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .output()
        .unwrap();
    assert!(probe.status.success(), "first frame PNG decode failed");
    let first = image::load_from_memory(&probe.stdout).unwrap();
    let (w, h) = (first.width(), first.height());

    let raw = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(mp4)
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"])
        .output()
        .unwrap();
    assert!(raw.status.success(), "rawvideo decode failed");
    let stride = (w as usize) * (h as usize) * 3;
    assert!(stride > 0 && raw.stdout.len().is_multiple_of(stride));
    let frames = raw
        .stdout
        .chunks_exact(stride)
        .map(|chunk| chunk.to_vec())
        .collect();
    (w, h, frames)
}

fn pixel_rgb(frame: &[u8], width: u32, x: u32, y: u32) -> (u8, u8, u8) {
    let off = ((y as usize) * (width as usize) + (x as usize)) * 3;
    (frame[off], frame[off + 1], frame[off + 2])
}

/// Build one single-GOP 160x96 H.264 Annex-B clip with 4 segments of 6 frames each:
///  0..6:  90° CCW raw (red bar on LEFT edge -> TOP after 90° CW)
///  6..12: 0° upright  (green bar on TOP edge)
/// 12..18: 180° raw    (blue bar on BOTTOM edge -> TOP after 180°)
/// 18..24: 270° CW raw (yellow bar on RIGHT edge -> TOP after 270° CW)
fn make_four_rotation_h264_units(ffmpeg: &Path, dir: &Path) -> Vec<Vec<u8>> {
    let raw_h264 = dir.join("source.h264");
    let status = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=160x96:r=10:d=0.6,drawbox=x=0:y=0:w=24:h=96:c=red:t=fill",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=160x96:r=10:d=0.6,drawbox=x=0:y=0:w=160:h=24:c=green:t=fill",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=160x96:r=10:d=0.6,drawbox=x=0:y=72:w=160:h=24:c=blue:t=fill",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=160x96:r=10:d=0.6,drawbox=x=136:y=0:w=24:h=96:c=yellow:t=fill",
            "-filter_complex",
            "[0:v][1:v][2:v][3:v]concat=n=4:v=1:a=0",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "100",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "h264",
        ])
        .arg(&raw_h264)
        .status()
        .unwrap();
    assert!(status.success());
    let units = split_h264_access_units(&fs::read(&raw_h264).unwrap());
    assert_eq!(units.len(), 24);
    units
}

#[test]
fn h264_constant_portrait_and_mid_call_rotations_export_upright_mp4() {
    let Some(ffmpeg) = find_ffmpeg(None) else {
        return;
    };
    if !probe_ffmpeg_capabilities(Some(&ffmpeg)).h264_encode {
        return;
    }
    let dir = temp_dir("wx-rec-rot");
    let units = make_four_rotation_h264_units(&ffmpeg, &dir);

    // 0. Constant 0° H.264 keeps lossless stream copy at original 160x96 dimensions.
    let mut copy_zero = RawVideoWriter::create(&dir, "zero", CallVideoCodec::H264).unwrap();
    for unit in &units[..6] {
        assert!(copy_zero
            .write_frame(RecordedVideoFrame {
                codec: CallVideoCodec::H264,
                bytes: unit,
                flags: 0,
                rotation_degrees: 0,
                codec_config: None,
            })
            .unwrap());
    }
    let zero_mp4 = copy_zero.finish(&default_budget()).unwrap().unwrap();
    assert_eq!(zero_mp4.extension().and_then(|e| e.to_str()), Some("mp4"));
    let (zw, zh, zframes) = decode_mp4_rgb_frames(&ffmpeg, &zero_mp4);
    assert_eq!((zw, zh), (160, 96));
    assert_eq!(zframes.len(), 6);

    // 1. Constant 90° H.264 exports lossless MP4 with upright 96x160 auto-rotated display.
    let mut portrait = RawVideoWriter::create(&dir, "portrait", CallVideoCodec::H264).unwrap();
    for unit in &units[..6] {
        assert!(portrait
            .write_frame(RecordedVideoFrame {
                codec: CallVideoCodec::H264,
                bytes: unit,
                flags: 0,
                rotation_degrees: 90,
                codec_config: None,
            })
            .unwrap());
    }
    let portrait_mp4 = portrait.finish(&default_budget()).unwrap().unwrap();
    assert_eq!(
        portrait_mp4.extension().and_then(|e| e.to_str()),
        Some("mp4")
    );
    let (pw, ph, pframes) = decode_mp4_rgb_frames(&ffmpeg, &portrait_mp4);
    assert_eq!((pw, ph), (96, 160));
    assert_eq!(pframes.len(), 6);
    let (r, g, b) = pixel_rgb(&pframes[3], pw, 48, 8);
    assert!(
        r > 200 && g < 40 && b < 40,
        "expected red top: ({r},{g},{b})"
    );
    let (r, g, b) = pixel_rgb(&pframes[3], pw, 48, 150);
    assert!(
        r < 30 && g < 30 && b < 30,
        "expected black bottom: ({r},{g},{b})"
    );

    // 2. Mixed 90 -> 0 -> 180 -> 270 mid-GOP exports 160x160 upright MP4 with every run upright.
    let mut mixed = RawVideoWriter::create(&dir, "mixed", CallVideoCodec::H264).unwrap();
    let rotations = [90u16, 0, 180, 270];
    for (i, unit) in units.iter().enumerate() {
        assert!(mixed
            .write_frame(RecordedVideoFrame {
                codec: CallVideoCodec::H264,
                bytes: unit,
                flags: 0,
                rotation_degrees: rotations[i / 6],
                codec_config: None,
            })
            .unwrap());
    }
    let mixed_mp4 = mixed.finish(&default_budget()).unwrap().unwrap();
    let (mw, mh, mframes) = decode_mp4_rgb_frames(&ffmpeg, &mixed_mp4);
    assert_eq!((mw, mh), (160, 160));
    assert_eq!(mframes.len(), 24);

    // Portrait runs occupy x=32..128, y=0..160; landscape runs occupy x=0..160, y=32..128.
    let (r, g, b) = pixel_rgb(&mframes[3], mw, 80, 8);
    assert!(
        r > 200 && g < 40 && b < 40,
        "90° run top not red: ({r},{g},{b})"
    );
    let (r, g, b) = pixel_rgb(&mframes[9], mw, 80, 40);
    assert!(
        g > 100 && r < 40 && b < 40,
        "0° run top not green: ({r},{g},{b})"
    );
    let (r, g, b) = pixel_rgb(&mframes[15], mw, 80, 40);
    assert!(
        b > 200 && r < 40 && g < 40,
        "180° run top not blue: ({r},{g},{b})"
    );
    let (r, g, b) = pixel_rgb(&mframes[21], mw, 80, 8);
    assert!(
        r > 200 && g > 200 && b < 40,
        "270° run top not yellow: ({r},{g},{b})"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn failed_h264_transcode_falls_back_to_stream_copy_mp4() {
    let Some(ffmpeg) = find_ffmpeg(None) else {
        return;
    };
    if !probe_ffmpeg_capabilities(Some(&ffmpeg)).h264_encode {
        return;
    }
    let dir = temp_dir("wx-rec-fallback");
    let units = make_four_rotation_h264_units(&ffmpeg, &dir);

    let mut fallback = RawVideoWriter::create(&dir, "fallback", CallVideoCodec::H264).unwrap();
    for unit in &units[..6] {
        assert!(fallback
            .write_frame(RecordedVideoFrame {
                codec: CallVideoCodec::H264,
                bytes: unit,
                flags: 0,
                rotation_degrees: 90,
                codec_config: None,
            })
            .unwrap());
    }
    fallback.close_raw_file().unwrap();
    let broken_plan = VideoExportPlan::FilterComplex {
        graph: "[0:v]nonexistent_filter_xyz[out]".to_string(),
    };
    let fallback_out =
        fallback.export_with_plan(&ffmpeg, 1000, None, &broken_plan, &default_budget());
    assert_eq!(
        fallback_out.extension().and_then(|e| e.to_str()),
        Some("mp4"),
        "expected stream-copy MP4 fallback when transcode fails"
    );
    let (fw, fh, fframes) = decode_mp4_rgb_frames(&ffmpeg, &fallback_out);
    assert_eq!((fw, fh), (160, 96));
    assert_eq!(fframes.len(), 6);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn h264_mid_call_resolution_change_keeps_full_size_and_rotation_alignment() {
    let Some(ffmpeg) = find_ffmpeg(None) else {
        return;
    };
    if !probe_ffmpeg_capabilities(Some(&ffmpeg)).h264_encode {
        return;
    }
    let dir = temp_dir("wx-rec-resize");
    let seg1_path = dir.join("seg1_160x96.h264");
    let seg2_path = dir.join("seg2_320x192.h264");

    // Segment 1: 160x96 @ 24 fps VUI, 6 frames, red on LEFT (needs 90° CW).
    assert!(Command::new(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=160x96:r=24:d=0.25,drawbox=x=0:y=0:w=24:h=96:c=red:t=fill",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "100",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "h264",
        ])
        .arg(&seg1_path)
        .status()
        .unwrap()
        .success());

    // Segment 2: 320x192 @ 15 fps VUI, 6 frames green on LEFT (90° CW) + 6 frames blue on TOP (0°).
    assert!(Command::new(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=320x192:r=15:d=0.4,drawbox=x=0:y=0:w=48:h=192:c=green:t=fill",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=320x192:r=15:d=0.4,drawbox=x=0:y=0:w=320:h=48:c=blue:t=fill",
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1:a=0",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "100",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "h264",
        ])
        .arg(&seg2_path)
        .status()
        .unwrap()
        .success());

    let seg1_units = split_h264_access_units(&fs::read(&seg1_path).unwrap());
    let seg2_units = split_h264_access_units(&fs::read(&seg2_path).unwrap());
    assert_eq!(seg1_units.len(), 6);
    assert_eq!(seg2_units.len(), 12);

    // Mixed orientation across a mid-call 160x96 -> 320x192 resolution change:
    // frames 0..6 (160x96 @ 90°), frames 6..12 (320x192 @ 90°), frames 12..18 (320x192 @ 0°).
    let mut writer = RawVideoWriter::create(&dir, "resize-mixed", CallVideoCodec::H264).unwrap();
    for unit in &seg1_units {
        assert!(writer
            .write_frame(RecordedVideoFrame {
                codec: CallVideoCodec::H264,
                bytes: unit,
                flags: 0,
                rotation_degrees: 90,
                codec_config: None,
            })
            .unwrap());
    }
    for (i, unit) in seg2_units.iter().enumerate() {
        let rot = if i < 6 { 90 } else { 0 };
        assert!(writer
            .write_frame(RecordedVideoFrame {
                codec: CallVideoCodec::H264,
                bytes: unit,
                flags: 0,
                rotation_degrees: rot,
                codec_config: None,
            })
            .unwrap());
    }
    assert_eq!(writer.canvas_size(), Some((320, 320)));
    let mp4 = writer.finish(&default_budget()).unwrap().unwrap();
    let (w, h, frames) = decode_mp4_rgb_frames(&ffmpeg, &mp4);
    // Must export at the largest rotated size (320x320), not downscaled to 160x160.
    assert_eq!((w, h), (320, 320));
    assert_eq!(frames.len(), 18);

    // Frame 3 (160x96, 90°): red bar rotated to TOP.
    let (r, g, b) = pixel_rgb(&frames[3], w, 160, 16);
    assert!(
        r > 200 && g < 40 && b < 40,
        "seg1 90° top not red: ({r},{g},{b})"
    );
    // Frame 9 (320x192, 90°): green bar rotated to TOP.
    let (r, g, b) = pixel_rgb(&frames[9], w, 160, 16);
    assert!(
        g > 100 && r < 40 && b < 40,
        "seg2 90° top not green: ({r},{g},{b})"
    );
    // Frame 15 (320x192, 0° AFTER resolution change): blue bar must remain at TOP of landscape
    // band (y=64..256), proving timestamp-based overlay did not reset at the size change.
    let (r, g, b) = pixel_rgb(&frames[15], w, 160, 80);
    assert!(
        b > 200 && r < 40 && g < 40,
        "seg2 0° top not blue after resolution change: ({r},{g},{b})"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mid_call_h264_start_skips_leading_pframes_and_keeps_rotation_aligned() {
    let Some(ffmpeg) = find_ffmpeg(None) else {
        return;
    };
    if !probe_ffmpeg_capabilities(Some(&ffmpeg)).h264_encode {
        return;
    }
    let dir = temp_dir("wx-rec-midstart");
    let raw_h264 = dir.join("two_gops.h264");
    // GOP 1 (0..6): blue; GOP 2 (6..12): red on LEFT (90°), then green on TOP (0°) at 12..18.
    let status = Command::new(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=160x96:r=10:d=0.6",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=160x96:r=10:d=0.6,drawbox=x=0:y=0:w=24:h=96:c=red:t=fill",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=160x96:r=10:d=0.6,drawbox=x=0:y=0:w=160:h=24:c=green:t=fill",
            "-filter_complex",
            "[0:v][1:v][2:v]concat=n=3:v=1:a=0",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "6",
            "-keyint_min",
            "6",
            "-sc_threshold",
            "0",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "h264",
        ])
        .arg(&raw_h264)
        .status()
        .unwrap();
    assert!(status.success());

    let units = split_h264_access_units(&fs::read(&raw_h264).unwrap());
    assert_eq!(units.len(), 18);
    let cached_cfg = extract_config_and_sps(CallVideoCodec::H264, &units[0])
        .0
        .expect("frame 0 carries SPS/PPS");

    // Start recording mid-GOP at unit 2 (4 leading P-frames before the GOP 2 IDR at unit 6).
    // Strip SPS/PPS from unit 6 so the writer must prepend cached_cfg to make it decodable.
    let bare_idr_unit6: Vec<u8> = split_annexb_nals(&units[6])
        .into_iter()
        .filter(|(nal, sc_len)| {
            let nt = nal.get(*sc_len).map_or(0, |b| b & 0x1f);
            !matches!(nt, 7 | 8)
        })
        .flat_map(|(nal, _)| nal.iter().copied())
        .collect();
    assert!(
        extract_config_and_sps(CallVideoCodec::H264, &bare_idr_unit6)
            .0
            .is_none()
    );

    let mut writer = RawVideoWriter::create(&dir, "midstart", CallVideoCodec::H264).unwrap();
    for (i, unit) in units.iter().enumerate().skip(2) {
        let rot = if i < 12 { 90 } else { 0 };
        let bytes = if i == 6 {
            bare_idr_unit6.as_slice()
        } else {
            unit.as_slice()
        };
        let wrote = writer
            .write_frame(RecordedVideoFrame {
                codec: CallVideoCodec::H264,
                bytes,
                flags: 0,
                rotation_degrees: rot,
                codec_config: Some(&cached_cfg),
            })
            .unwrap();
        assert_eq!(wrote, i >= 6, "unit {i} write mismatch");
    }
    let mp4 = writer.finish(&default_budget()).unwrap().unwrap();
    let (w, h, frames) = decode_mp4_rgb_frames(&ffmpeg, &mp4);
    assert_eq!((w, h), (160, 160));
    assert_eq!(frames.len(), 12);

    // Decoded frame 5 is the last 90° red frame; decoded frame 6 is the first 0° green frame.
    let (r, g, b) = pixel_rgb(&frames[5], w, 80, 8);
    assert!(
        r > 200 && g < 40 && b < 40,
        "frame 5 not upright red: ({r},{g},{b})"
    );
    let (r, g, b) = pixel_rgb(&frames[6], w, 80, 40);
    assert!(
        g > 100 && r < 40 && b < 40,
        "frame 6 not upright green: ({r},{g},{b})"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mjpeg_mixed_rotation_in_leading_dash_dir_exports_upright() {
    let Some(ffmpeg) = find_ffmpeg(None) else {
        return;
    };
    if !probe_ffmpeg_capabilities(Some(&ffmpeg)).h264_encode {
        return;
    }
    let base = temp_dir("wx-rec-mjpeg");
    let dir = base.join("-dash-rec");
    fs::create_dir_all(&dir).unwrap();

    let make_jpeg = |rot90: bool| {
        let img = image::RgbImage::from_fn(96, 64, |x, y| {
            if rot90 {
                if x < 16 {
                    image::Rgb([240, 10, 10])
                } else {
                    image::Rgb([0, 0, 0])
                }
            } else if y < 16 {
                image::Rgb([10, 220, 10])
            } else {
                image::Rgb([0, 0, 0])
            }
        });
        let mut buf = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut buf, image::ImageFormat::Jpeg)
            .unwrap();
        buf.into_inner()
    };
    let j90 = make_jpeg(true);
    let j0 = make_jpeg(false);

    let mut writer = RawVideoWriter::create(&dir, "clip", CallVideoCodec::Jpeg).unwrap();
    for _ in 0..3 {
        writer
            .write_frame(RecordedVideoFrame {
                codec: CallVideoCodec::Jpeg,
                bytes: &j90,
                flags: 0,
                rotation_degrees: 90,
                codec_config: None,
            })
            .unwrap();
    }
    for _ in 0..3 {
        writer
            .write_frame(RecordedVideoFrame {
                codec: CallVideoCodec::Jpeg,
                bytes: &j0,
                flags: 0,
                rotation_degrees: 0,
                codec_config: None,
            })
            .unwrap();
    }
    let mp4 = writer.finish(&default_budget()).unwrap().unwrap();
    assert_eq!(mp4.extension().and_then(|e| e.to_str()), Some("mp4"));
    let (w, h, frames) = decode_mp4_rgb_frames(&ffmpeg, &mp4);
    assert_eq!((w, h), (96, 96));
    assert_eq!(frames.len(), 6);
    let (r, g, b) = pixel_rgb(&frames[1], w, 48, 6);
    assert!(
        r > 180 && g < 50 && b < 50,
        "90° JPEG top not red: ({r},{g},{b})"
    );
    let (r, g, b) = pixel_rgb(&frames[4], w, 48, 22);
    assert!(
        g > 160 && r < 50 && b < 50,
        "0° JPEG top not green: ({r},{g},{b})"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn export_policy_keeps_30s_primary_copy_and_skips_transcode_on_copy_timeout() {
    let t0 = Instant::now();
    let budget = FinishBudget::default_from(t0);

    // Plain 0° stream copy gets the full 30 s primary copy limit, not the shorter fallback limit.
    let mut seen = Vec::new();
    let ok = execute_export_policy(
        CallVideoCodec::H264,
        &VideoExportPlan::Copy {
            display_rotation_ccw: None,
        },
        None,
        &budget,
        || t0,
        |step, timeout| {
            seen.push((format!("{step:?}"), timeout));
            FfmpegOutcome::Succeeded
        },
    );
    assert!(ok);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].1, Duration::from_secs(30));

    // Rotated primary copy also gets 30 s; if it times out on slow I/O, do not launch a slower
    // transcode or a second copy.
    let fallback_tx = VideoExportPlan::SimpleTranscode {
        vf: Some("transpose=1".to_string()),
    };
    seen.clear();
    let ok = execute_export_policy(
        CallVideoCodec::H264,
        &VideoExportPlan::Copy {
            display_rotation_ccw: Some(-90),
        },
        Some(&fallback_tx),
        &budget,
        || t0,
        |step, timeout| {
            seen.push((format!("{step:?}"), timeout));
            FfmpegOutcome::TimedOut
        },
    );
    assert!(!ok);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].1, Duration::from_secs(30));

    // If `-display_rotation` fails (e.g. older FFmpeg), fall back to transcode (25 s budget),
    // then plain copy with the shorter 15 s fallback limit.
    let clock = Cell::new(t0);
    seen.clear();
    let ok = execute_export_policy(
        CallVideoCodec::H265,
        &VideoExportPlan::Copy {
            display_rotation_ccw: Some(-90),
        },
        Some(&fallback_tx),
        &budget,
        || clock.get(),
        |step, timeout| {
            seen.push((format!("{step:?}"), timeout));
            match step {
                ExportStep::Copy {
                    display_rotation_ccw: Some(_),
                } => FfmpegOutcome::Failed,
                ExportStep::Transcode(_) => {
                    clock.set(clock.get() + Duration::from_secs(5));
                    FfmpegOutcome::Failed
                }
                ExportStep::Copy {
                    display_rotation_ccw: None,
                } => FfmpegOutcome::Succeeded,
            }
        },
    );
    assert!(ok);
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].1, Duration::from_secs(30));
    assert_eq!(seen[1].1, Duration::from_secs(25));
    assert_eq!(seen[2].1, Duration::from_secs(15));
}

#[test]
fn export_policy_shares_recording_deadline_and_skips_transcode_once_budget_exhausted() {
    let t0 = Instant::now();
    let budget = FinishBudget::default_from(t0);
    let clock = Cell::new(t0);
    let mixed_plan = VideoExportPlan::FilterComplex {
        graph: "[0:v]null[out]".to_string(),
    };

    // Track 1 consumes the 25 s transcode budget and times out, then finishes its fallback copy
    // inside the remaining 15 s of the 40 s recording budget.
    let mut track1_steps = Vec::new();
    let ok1 = execute_export_policy(
        CallVideoCodec::H264,
        &mixed_plan,
        None,
        &budget,
        || clock.get(),
        |step, timeout| {
            track1_steps.push((matches!(step, ExportStep::Transcode(_)), timeout));
            match step {
                ExportStep::Transcode(_) => {
                    clock.set(clock.get() + Duration::from_secs(25));
                    FfmpegOutcome::TimedOut
                }
                ExportStep::Copy { .. } => {
                    clock.set(clock.get() + Duration::from_secs(2));
                    FfmpegOutcome::Succeeded
                }
            }
        },
    );
    assert!(ok1);
    assert_eq!(
        track1_steps,
        vec![
            (true, Duration::from_secs(25)),
            (false, Duration::from_secs(15)),
        ]
    );

    // Track 2 starts at t = 27 s: transcode budget (25 s) is already exhausted, so it skips
    // transcoding completely and goes straight to plain stream copy with the remaining 13 s.
    let mut track2_steps = Vec::new();
    let ok2 = execute_export_policy(
        CallVideoCodec::H265,
        &mixed_plan,
        None,
        &budget,
        || clock.get(),
        |step, timeout| {
            track2_steps.push((matches!(step, ExportStep::Transcode(_)), timeout));
            clock.set(clock.get() + Duration::from_secs(1));
            FfmpegOutcome::Succeeded
        },
    );
    assert!(ok2);
    assert_eq!(track2_steps, vec![(false, Duration::from_secs(13))]);

    // Track 3 (MJPEG, not stream-copyable) skips transcoding immediately once budget is used up.
    let mut mjpeg_calls = 0usize;
    let ok3 = execute_export_policy(
        CallVideoCodec::Jpeg,
        &mixed_plan,
        None,
        &budget,
        || clock.get(),
        |_, _| {
            mjpeg_calls += 1;
            FfmpegOutcome::Succeeded
        },
    );
    assert!(!ok3);
    assert_eq!(mjpeg_calls, 0);

    // Once the overall 40 s recording deadline is reached, no FFmpeg process is spawned so
    // manifest.json is still written promptly.
    clock.set(t0 + Duration::from_secs(40));
    let mut past_deadline_calls = 0usize;
    let ok4 = execute_export_policy(
        CallVideoCodec::H264,
        &mixed_plan,
        None,
        &budget,
        || clock.get(),
        |_, _| {
            past_deadline_calls += 1;
            FfmpegOutcome::Succeeded
        },
    );
    assert!(!ok4);
    assert_eq!(past_deadline_calls, 0);
}

#[test]
fn call_recorder_finish_with_exhausted_transcode_budget_writes_manifest_via_copy() {
    let Some(ffmpeg) = find_ffmpeg(None) else {
        return;
    };
    if !probe_ffmpeg_capabilities(Some(&ffmpeg)).h264_encode {
        return;
    }
    let dir = temp_dir("wx-rec-budget-manifest");
    let units = make_four_rotation_h264_units(&ffmpeg, &dir);
    let rec_dir = dir.join("rec");
    let mut recorder = CallRecorder::start(rec_dir.clone(), 16_000, 1).unwrap();

    // Two mixed-orientation H.264 tracks (90° -> 0°).
    for track_id in [1u32, 2u32] {
        for (i, unit) in units[..12].iter().enumerate() {
            let rot = if i < 6 { 90 } else { 0 };
            recorder.record_rx_track_video(
                track_id,
                Some(&format!("peer{track_id}")),
                RecordedVideoFrame {
                    codec: CallVideoCodec::H264,
                    bytes: unit,
                    flags: 0,
                    rotation_degrees: rot,
                    codec_config: None,
                },
            );
        }
    }

    // Inject an already-exhausted transcode budget with remaining overall copy budget.
    let now = Instant::now();
    let report = recorder
        .finish_with_budget(FinishBudget {
            overall_deadline: now + Duration::from_secs(15),
            transcode_deadline: now,
            primary_copy_limit: FFMPEG_PRIMARY_COPY_TIMEOUT,
            fallback_copy_limit: FFMPEG_FALLBACK_COPY_TIMEOUT,
        })
        .unwrap();

    let manifest = report.manifest.as_deref().expect("manifest written");
    assert!(Path::new(manifest).is_file());
    for track_id in [1u32, 2u32] {
        let out = report
            .video_rx_tracks
            .get(&track_id)
            .expect("track finalized via stream copy");
        assert!(
            out.ends_with(".mp4"),
            "expected stream-copy mp4 for track {track_id}, got {out}"
        );
        // Plain stream copy keeps the raw 160x96 dimensions instead of transcoding to 160x160.
        let (w, h, frames) = decode_mp4_rgb_frames(&ffmpeg, Path::new(out));
        assert_eq!((w, h), (160, 96));
        assert_eq!(frames.len(), 12);
    }

    let _ = fs::remove_dir_all(&dir);
}
