use super::*;
use crate::video::probe_ffmpeg_capabilities;
use std::io::Cursor;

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
fn normalize_rotation_clamps_to_quarter_turns() {
    assert_eq!(normalize_rotation(0), 0);
    assert_eq!(normalize_rotation(90), 90);
    assert_eq!(normalize_rotation(180), 180);
    assert_eq!(normalize_rotation(270), 270);
    assert_eq!(normalize_rotation(360), 0);
    assert_eq!(normalize_rotation(450), 90);
    assert_eq!(normalize_rotation(45), 0);
}

#[test]
fn plan_video_export_keeps_copy_for_constant_zero_and_avoids_square_pad_for_same_aspect() {
    assert_eq!(
        plan_video_export(CallVideoCodec::H264, &[run(0, 29, 0)]),
        VideoExportPlan::Copy
    );
    assert_eq!(
        plan_video_export(CallVideoCodec::H265, &[run(0, 29, 0)]),
        VideoExportPlan::Copy
    );
    assert_eq!(
        plan_video_export(CallVideoCodec::Jpeg, &[run(0, 29, 0)]),
        VideoExportPlan::SimpleTranscode { vf: None }
    );
    assert_eq!(
        plan_video_export(CallVideoCodec::H264, &[run(0, 29, 90)]),
        VideoExportPlan::SimpleTranscode {
            vf: Some("transpose=1,pad=ceil(iw/2)*2:ceil(ih/2)*2"),
        }
    );

    let same_aspect = plan_video_export(CallVideoCodec::H264, &[run(0, 9, 0), run(10, 10, 180)]);
    let VideoExportPlan::FilterComplex { graph } = same_aspect else {
        panic!("expected FilterComplex for 0/180 mix");
    };
    assert!(!graph.contains("max(iw"), "unexpected square pad: {graph}");
    assert!(graph.contains("enable='eq(n,10)'"), "graph: {graph}");

    let mixed_aspect = plan_video_export(
        CallVideoCodec::H264,
        &[run(0, 9, 90), run(10, 19, 0), run(20, 29, 90)],
    );
    let VideoExportPlan::FilterComplex { graph } = mixed_aspect else {
        panic!("expected FilterComplex for 90/0 mix");
    };
    assert!(
        graph.contains("ceil(max(iw\\,ih)/2)*2"),
        "expected square pad: {graph}"
    );
    // 90° has two runs and 0° has one, so 90° should be the base layer.
    assert!(
        graph.contains("[p90][p0]overlay=0:0:enable='between(n,10,19)'[out]"),
        "graph: {graph}"
    );
}

#[test]
fn has_vcl_slice_distinguishes_parameter_sets_from_video_slices() {
    let h264_sps_pps = [0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xce];
    assert!(!has_vcl_slice(CallVideoCodec::H264, &h264_sps_pps));
    let h264_idr = [0, 0, 0, 1, 0x65, 0x88, 0x84];
    assert!(has_vcl_slice(CallVideoCodec::H264, &h264_idr));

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
    assert!(writer
        .write_frame(RecordedVideoFrame {
            codec: CallVideoCodec::H264,
            bytes: &h264_idr,
            flags: 0,
            rotation_degrees: 90,
            codec_config: None,
        })
        .unwrap());
    assert_eq!(writer.frames, 1);
    assert_eq!(writer.rotation_runs, vec![run(0, 0, 90)]);
    drop(writer);
    let mut expected = h264_sps_pps.to_vec();
    expected.extend_from_slice(&h264_idr);
    assert_eq!(fs::read(dir.join("oob.h264")).unwrap(), expected);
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

#[test]
fn h264_constant_portrait_and_mid_call_rotations_export_upright_mp4() {
    let Some(ffmpeg) = find_ffmpeg(None) else {
        return;
    };
    if !probe_ffmpeg_capabilities(Some(&ffmpeg)).h264_encode {
        return;
    }
    let dir = temp_dir("wx-rec-rot");

    // Build one single-GOP 160x96 H.264 Annex-B clip with 4 segments of 6 frames each:
    //  0..6:  90° CCW raw (red bar on LEFT edge -> TOP after 90° CW)
    //  6..12: 0° upright  (green bar on TOP edge)
    // 12..18: 180° raw    (blue bar on BOTTOM edge -> TOP after 180°)
    // 18..24: 270° CW raw (yellow bar on RIGHT edge -> TOP after 270° CW)
    let raw_h264 = dir.join("source.h264");
    let status = Command::new(&ffmpeg)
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
    let zero_mp4 = copy_zero.finish().unwrap();
    let (zw, zh, zframes) = decode_mp4_rgb_frames(&ffmpeg, &zero_mp4);
    assert_eq!((zw, zh), (160, 96));
    assert_eq!(zframes.len(), 6);

    // 1. Constant 90° portrait recording exports exact 96x160 upright MP4 without black bars.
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
    let portrait_mp4 = portrait.finish().unwrap();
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
    let mixed_mp4 = mixed.finish().unwrap();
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
    let mp4 = writer.finish().unwrap();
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

    let mut writer = RawVideoWriter::create(&dir, "mjpeg", CallVideoCodec::Jpeg).unwrap();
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
    let mp4 = writer.finish().unwrap();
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
