//! How a playback copy follows its source, checked on generated videos.
use super::*;

const PICTURE: &str = "testsrc2=size=";

struct Fixture(wechat_platform::PrivateTempDir);

impl Fixture {
    fn new() -> Self {
        Self(wechat_platform::private_tempdir("wechat-video-source-test-").unwrap())
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.path().join(name)
    }

    fn ffmpeg(&self, args: &[&str], name: &str) -> std::path::PathBuf {
        let path = self.path(name);
        assert!(Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y"])
            .args(args)
            .arg(&path)
            .status()
            .unwrap()
            .success());
        path
    }

    /// Two seconds of moving H.264 picture and AAC sound.
    fn source(&self, picture: &str, video: &[&str]) -> std::path::PathBuf {
        let picture = format!("{PICTURE}{picture}:duration=2");
        let mut args = vec!["-f", "lavfi", "-i", &picture];
        args.extend(["-f", "lavfi", "-i", "sine=frequency=440:duration=2"]);
        args.extend(["-c:v", "libx264", "-preset", "ultrafast"]);
        args.extend(["-pix_fmt", "yuv420p"]);
        args.extend(video);
        args.extend(["-c:a", "aac", "-b:a", "64000", "-ar", "44100"]);
        self.ffmpeg(&args, "source.mp4")
    }

    fn prepare(&self, source: &Path) -> Result<std::path::PathBuf> {
        let seconds = inspect(source).container_duration.ceil() as u32;
        let output = self.path("normal.mp4");
        std::fs::write(&output, prepare_normal_file(source, seconds, || Ok(()))?)?;
        Ok(output)
    }
}

fn inspect(path: &Path) -> VideoProbe {
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    probe(path, false, Frames::Packets, deadline, &mut || Ok(())).unwrap()
}

fn ffprobe_json(path: &Path, args: &[&str]) -> serde_json::Value {
    let output = Command::new("ffprobe")
        .args(["-v", "error"])
        .args(args)
        .args(["-of", "json"])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

/// A hash of the decoded pictures, whatever container holds them.
fn video_hash(path: &Path) -> Vec<u8> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-map",
            "0:v:0",
            "-fps_mode",
            "passthrough",
            "-f",
            "md5",
            "-",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    output.stdout
}

/// Corrupt `flip_len` bytes inside `damaged_count` evenly spaced packets of
/// `stream_spec` (e.g. `v:0` or `a:0`), leaving MP4 container boxes intact.
fn corrupt_packets(path: &Path, stream_spec: &str, damaged_count: usize, flip_len: usize) {
    let report = ffprobe_json(
        path,
        &[
            "-select_streams",
            stream_spec,
            "-show_entries",
            "packet=pos,size",
        ],
    );
    let packets = report["packets"].as_array().unwrap();
    let mut bytes = std::fs::read(path).unwrap();
    let step = (packets.len() / damaged_count.max(1)).max(1);
    let mut damaged = 0usize;
    for packet in packets.iter().step_by(step) {
        if damaged >= damaged_count {
            break;
        }
        let pos: usize = packet["pos"].as_str().unwrap().parse().unwrap();
        let size: usize = packet["size"].as_str().unwrap().parse().unwrap();
        if size <= flip_len + 16 {
            continue;
        }
        let start = pos + size / 2;
        for byte in &mut bytes[start..start + flip_len] {
            *byte ^= 0xff;
        }
        damaged += 1;
    }
    assert_eq!(damaged, damaged_count);
    std::fs::write(path, bytes).unwrap();
}

/// Corrupt `flip_len` bytes in one non-keyframe (P/B) video packet early in a
/// multi-frame GOP, leaving container boxes intact.
fn corrupt_non_keyframe_packet(path: &Path, flip_len: usize) {
    let report = ffprobe_json(
        path,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pos,size,flags",
        ],
    );
    let packets = report["packets"].as_array().unwrap();
    let target = packets
        .iter()
        .skip(5)
        .find(|packet| {
            let is_key = packet["flags"].as_str().unwrap_or_default().contains('K');
            let size = packet["size"]
                .as_str()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            !is_key && size > flip_len + 16
        })
        .expect("expected a non-keyframe packet in normal-GOP fixture");
    let pos: usize = target["pos"].as_str().unwrap().parse().unwrap();
    let size: usize = target["size"].as_str().unwrap().parse().unwrap();
    let mut bytes = std::fs::read(path).unwrap();
    let start = pos + size / 2;
    for byte in &mut bytes[start..start + flip_len] {
        *byte ^= 0xff;
    }
    std::fs::write(path, bytes).unwrap();
}

/// Overwrite `length` bytes inside the `mdat` payload without corrupting `moov`.
fn corrupt_mdat(path: &Path, fraction_num: usize, fraction_den: usize) {
    let mut bytes = std::fs::read(path).unwrap();
    let mut offset = 0usize;
    while offset + 8 <= bytes.len() {
        let size = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        assert!(size >= 8 && offset + size <= bytes.len());
        if &bytes[offset + 4..offset + 8] == b"mdat" {
            let payload_start = offset + 8;
            let payload_len = size - 8;
            let corrupt_len = payload_len * fraction_num / fraction_den;
            let start = payload_start + (payload_len - corrupt_len) / 2;
            for byte in &mut bytes[start..start + corrupt_len] {
                *byte ^= 0xff;
            }
            std::fs::write(path, bytes).unwrap();
            return;
        }
        offset += size;
    }
    panic!("no mdat box found");
}

#[test]
fn a_source_within_the_limits_keeps_its_video_but_not_its_metadata() {
    let files = Fixture::new();
    let source = files.source(
        "360x640:rate=24",
        &[
            "-b:v",
            "600k",
            "-maxrate",
            "600k",
            "-bufsize",
            "600k",
            "-metadata",
            "comment=private-note",
        ],
    );
    assert!(String::from_utf8_lossy(&std::fs::read(&source).unwrap()).contains("private-note"));
    let normal = files.prepare(&source).unwrap();
    assert_eq!(video_hash(&normal), video_hash(&source));
    let bytes = std::fs::read(&normal).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("private-note"));
    assert!(inspect(&normal).audio);
    // The encoder signs its work in an SEI unit, where a camera can put more.
    let signature = "x264 - core";
    assert!(String::from_utf8_lossy(&std::fs::read(&source).unwrap()).contains(signature));
    assert!(!String::from_utf8_lossy(&bytes).contains(signature));
}

fn build_rich_metadata_fixture(
    files: &Fixture,
    label: &str,
    picture: &str,
    (chapters_str, srt_str, cover_str): (&str, &str, &str),
) -> std::path::PathBuf {
    let base_video = format!("{PICTURE}{picture}:duration=2");
    files.ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            &base_video,
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=44100:duration=2",
            "-i",
            srt_str,
            "-i",
            cover_str,
            "-i",
            chapters_str,
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-map",
            "2:a:0",
            "-map",
            "3:s:0",
            "-map",
            "4:v:0",
            "-map_metadata",
            "5",
            "-map_chapters",
            "5",
            "-c:v:0",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt:v:0",
            "yuv420p",
            "-b:v:0",
            "600k",
            "-maxrate:v:0",
            "600k",
            "-bufsize:v:0",
            "600k",
            "-c:a",
            "aac",
            "-b:a",
            "64000",
            "-c:s",
            "mov_text",
            "-c:v:1",
            "copy",
            "-disposition:v:1",
            "attached_pic",
            "-timecode",
            "01:02:03:04",
            "-movflags",
            "use_metadata_tags",
            "-metadata",
            "creation_time=2024-05-06T07:08:09.000000Z",
            "-metadata",
            "location=+37.3318-122.0312/",
            "-metadata",
            "com.apple.quicktime.make=SecretMake",
            "-metadata",
            "com.apple.quicktime.model=SecretModel",
            "-metadata",
            "comment=GlobalSecretNote",
            "-metadata",
            "title=SecretMovieTitle",
            "-metadata:s:v:0",
            "creation_time=2024-05-06T07:08:09.000000Z",
            "-metadata:s:v:0",
            "handler_name=SecretVideoHandler",
            "-metadata:s:v:0",
            "language=fra",
            "-metadata:s:v:0",
            "location=+37.3318-122.0312/",
            "-metadata:s:a:0",
            "creation_time=2024-05-06T07:08:09.000000Z",
            "-metadata:s:a:0",
            "handler_name=SecretAudioHandler",
            "-metadata:s:a:0",
            "language=deu",
        ],
        &format!("rich_{label}.mov"),
    )
}

fn assert_metadata_stripped(prepared: &Path, label: &str, expect_copy: bool) {
    let out_report = ffprobe_json(
        prepared,
        &["-show_format", "-show_streams", "-show_chapters"],
    );
    let streams = out_report["streams"].as_array().unwrap();
    assert_eq!(streams.len(), 2, "{label}: {out_report}");
    assert_eq!(streams[0]["codec_type"], "video");
    assert_eq!(streams[1]["codec_type"], "audio");
    assert!(out_report["chapters"].as_array().unwrap().is_empty());

    for stream in streams {
        let tags = &stream["tags"];
        assert!(tags["creation_time"].is_null(), "{label}: {tags}");
        assert!(tags["location"].is_null(), "{label}: {tags}");
        assert!(
            tags["language"].is_null() || tags["language"] == "und",
            "{label}: {tags}"
        );
    }
    let format_tags = &out_report["format"]["tags"];
    assert!(
        format_tags["creation_time"].is_null(),
        "{label}: {format_tags}"
    );
    assert!(format_tags["location"].is_null(), "{label}: {format_tags}");

    let raw = std::fs::read(prepared).unwrap();
    let text = String::from_utf8_lossy(&raw);
    let json_text = serde_json::to_string(&out_report).unwrap();
    for forbidden in [
        "SecretMake",
        "SecretModel",
        "GlobalSecretNote",
        "SecretMovieTitle",
        "SecretVideoHandler",
        "SecretAudioHandler",
        "SecretChapterTitle",
        "SecretSubtitleText",
        "+37.3318",
        "2024-05-06",
        "01:02:03:04",
    ] {
        assert!(
            !text.contains(forbidden),
            "{label} leaked {forbidden} in bytes"
        );
        assert!(
            !json_text.contains(forbidden),
            "{label} leaked {forbidden} in probe JSON"
        );
    }
    if expect_copy {
        assert!(
            !text.contains("x264 - core"),
            "copied video leaked H.264 SEI"
        );
    }
}

#[test]
fn copied_and_encoded_videos_strip_global_stream_chapter_and_track_metadata() {
    let files = Fixture::new();
    let chapters = files.path("chapters.txt");
    std::fs::write(
        &chapters,
        ";FFMETADATA1\n\
         [CHAPTER]\n\
         TIMEBASE=1/1000\n\
         START=0\n\
         END=1000\n\
         title=SecretChapterTitle\n",
    )
    .unwrap();
    let srt = files.path("subs.srt");
    std::fs::write(
        &srt,
        "1\n00:00:00,000 --> 00:00:01,500\nSecretSubtitleText\n",
    )
    .unwrap();
    let cover = files.ffmpeg(
        &["-f", "lavfi", "-i", "color=c=red:s=64x64", "-frames:v", "1"],
        "cover.jpg",
    );
    let aux = (
        chapters.to_str().unwrap(),
        srt.to_str().unwrap(),
        cover.to_str().unwrap(),
    );

    for (label, picture, expect_copy) in [
        ("copied", "360x640:rate=24", true),
        ("encoded", "1080x1920:rate=24", false),
    ] {
        let rich = build_rich_metadata_fixture(&files, label, picture, aux);
        let src_report = ffprobe_json(&rich, &["-show_format", "-show_streams", "-show_chapters"]);
        assert!(
            src_report["streams"].as_array().unwrap().len() >= 5,
            "{label} source should carry extra audio, subtitle, cover art and timecode tracks"
        );
        assert_eq!(src_report["chapters"].as_array().unwrap().len(), 1);

        let prepared = files.prepare(&rich).unwrap();
        if expect_copy {
            assert_eq!(video_hash(&prepared), video_hash(&rich));
        } else {
            assert_ne!(video_hash(&prepared), video_hash(&rich));
        }
        assert_metadata_stripped(&prepared, label, expect_copy);
    }
}

#[test]
fn flipped_display_matrix_is_not_stream_copied() {
    let files = Fixture::new();
    let plain = files.source(
        "360x640:rate=24",
        &["-b:v", "600k", "-maxrate", "600k", "-bufsize", "600k"],
    );
    let plain_str = plain.to_str().unwrap();
    // `-display_vflip` writes a flip Display Matrix with `rotation == 0`,
    // which a rotation-only check would falsely treat as plain H.264.
    let flipped = files.ffmpeg(
        &["-display_vflip", "-i", plain_str, "-c", "copy"],
        "flipped.mp4",
    );
    let src_sd = ffprobe_json(
        &flipped,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream_side_data",
        ],
    );
    assert_eq!(
        src_sd["streams"][0]["side_data_list"][0]["rotation"].as_f64(),
        Some(0.0),
        "expected rotation == 0 on vflip source: {src_sd}"
    );
    assert!(!inspect(&flipped).plain_h264);
    let prepared = files.prepare(&flipped).unwrap();
    let report = ffprobe_json(
        &prepared,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream_side_data",
        ],
    );
    assert!(
        report["streams"][0]["side_data_list"]
            .as_array()
            .is_none_or(|list| list.iter().all(|d| d["side_data_type"] != "Display Matrix")),
        "encoded output should not retain a flip display matrix: {report}"
    );
}

#[test]
fn oversized_copy_falls_back_to_encoding_within_limit() {
    let files = Fixture::new();
    // Qualifying plain H.264 with copyable 124 kbit/s stereo AAC whose slight
    // audio overrun (+0.15 s, within `can_copy_audio`'s 0.2 s allowance) plus
    // container overhead pushes the remuxed copy past the budget-admitting cap,
    // while fallback encoding (64 kbit/s AAC trimmed to video duration) easily
    // fits under the cap.
    let source = files.ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:size=160x120:rate=10:duration=0.3",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=duration=0.45:sample_rate=48000:color=white:seed=1",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=duration=0.45:sample_rate=48000:color=white:seed=2",
            "-filter_complex",
            "[1:a][2:a]amerge=inputs=2[a]",
            "-map",
            "0:v",
            "-map",
            "[a]",
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-x264-params",
            "no-info=1",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "124k",
            "-ar",
            "48000",
        ],
        "copy_over_limit.mp4",
    );
    let probed = inspect(&source);
    assert!(probed.copy_audio);
    let raw_copy = files.ffmpeg(
        &[
            "-i",
            source.to_str().unwrap(),
            "-map",
            "0:V:0",
            "-map",
            "0:a:0?",
            "-map_metadata",
            "-1",
            "-map_metadata:s",
            "-1",
            "-map_chapters",
            "-1",
            "-sn",
            "-dn",
            "-c:v",
            "copy",
            "-bsf:v",
            "filter_units=remove_types=6",
            "-c:a",
            "copy",
            "-movflags",
            "+faststart",
        ],
        "probe_copy.mp4",
    );
    let copy_len = std::fs::metadata(&raw_copy).unwrap().len() as usize;
    let total_needed = (probed.video_bitrate + 128_000).max(96_000) as f64;
    let limit = (total_needed * probed.duration / (8.0 * 0.8)).ceil() as usize + 32;
    assert!(
        copy_len > limit,
        "test setup expects copy ({copy_len} B) to exceed budget-admitting limit ({limit} B)"
    );
    let limits = playback_limits(1);
    let budget = bitrate_budget_for(probed.duration, probed.audio, limit).unwrap();
    assert!(policy::can_copy_video(&probed, &limits, budget));

    // Direct copy must refuse the oversized output instead of returning Ok.
    let copy_out = files.path("direct_copy.mp4");
    File::create(&copy_out).unwrap();
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    let copy_err =
        copy_video(&source, &copy_out, &probed, limit, deadline, &mut || Ok(())).unwrap_err();
    assert!(
        codes::MEDIA_ENCODER_OUTPUT_LIMIT.is_in(&copy_err),
        "unexpected copy error: {copy_err:?}"
    );

    // Full preparation must fall back to encoding and succeed within `limit`.
    let bytes = prepare_normal_file_with(&source, 1, limit, None, || Ok(())).unwrap();
    assert!(
        bytes.len() <= limit,
        "encoded {} B > {limit} B",
        bytes.len()
    );
    let out = files.path("fallback.mp4");
    std::fs::write(&out, bytes).unwrap();
    let result = probe(&out, true, Frames::Decoded, deadline, &mut || Ok(())).unwrap();
    assert!((result.duration - probed.duration).abs() < 0.1);
}

#[test]
fn run_rejects_output_that_exceeds_limit_at_exit() {
    let files = Fixture::new();
    let out = files.path("quick.mp4");
    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-v",
            "error",
            "-nostdin",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:size=64x64:rate=5:duration=1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&out);
    let err = run_with_limit(
        command,
        Some(&out),
        128,
        Reports::Refused,
        Instant::now() + PREPARE_TIMEOUT,
        &mut || Ok(()),
    )
    .unwrap_err();
    assert!(
        codes::MEDIA_ENCODER_OUTPUT_LIMIT.is_in(&err),
        "unexpected error: {err:?}"
    );
}

#[test]
fn an_encoded_copy_keeps_a_slower_rate_and_a_lower_bitrate() {
    let files = Fixture::new();
    let source = files.source(
        "1080x1920:rate=24",
        &["-b:v", "500k", "-maxrate", "500k", "-bufsize", "250k"],
    );
    let normal = files.prepare(&source).unwrap();
    let (before, after) = (inspect(&source), inspect(&normal));
    assert_eq!((after.width, after.height), (720, 1280));
    assert!((after.frame_rate - 24.0).abs() < 0.1);
    // Rate control needs longer than two seconds to settle. The old fixed rate
    // gave more than three times the source's.
    assert!(after.video_bitrate < before.video_bitrate * 2);
}

#[test]
fn a_faster_source_is_reduced_to_thirty_frames() {
    let files = Fixture::new();
    let source = files.source("360x640:rate=60", &["-b:v", "600k"]);
    let normal = files.prepare(&source).unwrap();
    assert!((inspect(&normal).frame_rate - 30.0).abs() < 0.1);
}

#[test]
fn slightly_damaged_video_is_encoded_whole() {
    let files = Fixture::new();
    // Three seconds at 30 fps (90 frames), within copy limits so this covers
    // the copy path finding the damage and falling back to encoding.
    let source = files.ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            &format!("{PICTURE}360x640:rate=30:duration=3"),
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=3",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            "900k",
            "-maxrate",
            "900k",
            "-bufsize",
            "900k",
            "-g",
            "1",
            "-c:a",
            "aac",
            "-b:a",
            "64000",
        ],
        "slight_dmg.mp4",
    );
    // 3 out of 90 frames (3.3% <= 10%) lightly corrupted -> must succeed.
    corrupt_packets(&source, "v:0", 3, 8);
    let normal = files.prepare(&source).unwrap();
    assert_ne!(video_hash(&normal), video_hash(&source));
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    let result = probe(&normal, true, Frames::Decoded, deadline, &mut || Ok(())).unwrap();
    assert!((result.duration - 3.0).abs() < 0.1);

    // Delayed-start clean audio (+1 s edit-list offset) with 1 damaged video
    // frame must still succeed without a false-positive audio damage rejection.
    let delayed = files.ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            &format!("{PICTURE}360x640:rate=30:duration=3"),
            "-itsoffset",
            "1.0",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=3",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            "900k",
            "-g",
            "1",
            "-c:a",
            "aac",
            "-b:a",
            "64000",
        ],
        "delayed_audio_slight_dmg.mp4",
    );
    corrupt_packets(&delayed, "v:0", 1, 8);
    assert!(files.prepare(&delayed).is_ok());
}

/// Four seconds at 30 fps (120 frames) with normal multi-frame GOPs (`-g 60`
/// and x264 default B-frames), within copy limits. `-threads 1` keeps x264's
/// VBV output deterministic across CPU counts so corrupted bytes do not drift
/// into syntactically valid CABAC data.
fn normal_gop_fixture(files: &Fixture, name: &str) -> std::path::PathBuf {
    files.ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            &format!("{PICTURE}360x640:rate=30:duration=4"),
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=4",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-preset",
            "fast",
            "-g",
            "60",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            "900k",
            "-maxrate",
            "900k",
            "-bufsize",
            "900k",
            "-c:a",
            "aac",
            "-b:a",
            "64000",
        ],
        name,
    )
}

/// Find a B-frame packet in `base` whose `flip_len`-byte corruption triggers
/// H.264 error concealment (`decode_error_flags`) without an `AV_LOG_ERROR`
/// syntax error, and return a path to the corrupted copy.
fn write_concealed_b_frame_fixture(
    files: &Fixture,
    base: &Path,
    flip_len: usize,
) -> std::path::PathBuf {
    let packet_report = ffprobe_json(
        base,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pos,size,pts",
        ],
    );
    let frame_report = ffprobe_json(
        base,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "frame=pts,pict_type",
        ],
    );
    let b_pts: std::collections::HashSet<i64> = frame_report["frames"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|frame| frame["pict_type"] == "B")
        .filter_map(|frame| frame["pts"].as_i64())
        .collect();
    let whole = std::fs::read(base).unwrap();
    let candidate = files.path("concealed_b_frame.mp4");
    let single_thread_decode = |path: &Path, strict: bool| {
        let mut command = Command::new("ffmpeg");
        command.args(["-v", "error", "-nostdin", "-y"]);
        if strict {
            command.arg("-xerror");
        }
        command
            .args(["-threads", "1", "-filter_threads", "1", "-i"])
            .arg(path)
            .args(["-f", "null", "-"]);
        command.output().unwrap()
    };
    for packet in packet_report["packets"].as_array().unwrap().iter().rev() {
        let Some(pts) = packet["pts"].as_i64() else {
            continue;
        };
        if !b_pts.contains(&pts) {
            continue;
        }
        let Some(pos_str) = packet["pos"].as_str() else {
            continue;
        };
        let pos: usize = pos_str.parse().unwrap();
        let size: usize = packet["size"].as_str().unwrap().parse().unwrap();
        if size <= flip_len + 16 {
            continue;
        }
        let mut bytes = whole.clone();
        let start = pos + size / 2;
        for byte in &mut bytes[start..start + flip_len] {
            *byte ^= 0xff;
        }
        std::fs::write(&candidate, &bytes).unwrap();
        let tolerant = single_thread_decode(&candidate, false);
        let strict = single_thread_decode(&candidate, true);
        if tolerant.status.success()
            && tolerant.stderr.is_empty()
            && (!strict.status.success() || !strict.stderr.is_empty())
        {
            return candidate;
        }
    }
    panic!("expected a concealment-only damaged B-frame in normal-GOP fixture");
}

#[test]
fn normal_gop_single_damaged_p_frame_is_accepted_and_heavy_damage_is_refused() {
    let files = Fixture::new();
    let base = normal_gop_fixture(&files, "normal_gop_base.mp4");
    let whole = std::fs::read(&base).unwrap();

    // 1) One lightly damaged non-keyframe early in a 60-frame GOP must trigger
    // decode errors (forcing encode fallback + strict damage check) and still
    // succeed because dependent frames remain countable as undamaged.
    let single_p = files.path("normal_gop_single_p.mp4");
    std::fs::write(&single_p, &whole).unwrap();
    corrupt_non_keyframe_packet(&single_p, 8);
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    let mut strict = ffmpeg(&single_p, true);
    strict.args(["-f", "null", "-"]);
    assert!(
        execute(strict, None, deadline, &mut || Ok(())).is_err(),
        "damaged P-frame fixture must trigger decode errors"
    );
    let normal = files.prepare(&single_p).unwrap();
    assert_ne!(video_hash(&normal), video_hash(&single_p));
    let result = probe(&normal, true, Frames::Decoded, deadline, &mut || Ok(())).unwrap();
    assert!((result.duration - 4.0).abs() < 0.1);

    // 2) >10% damaged packets in the same normal-GOP video must still be refused.
    let heavy = files.path("normal_gop_15pct.mp4");
    std::fs::write(&heavy, &whole).unwrap();
    corrupt_packets(&heavy, "v:0", 18, 8);
    assert!(
        prepare_normal_file(&heavy, 4, || Ok(())).is_err(),
        "15% damaged normal-GOP video must be refused"
    );
}

#[test]
fn strict_copy_check_rejects_concealed_b_frame_damage() {
    let files = Fixture::new();
    let base = normal_gop_fixture(&files, "concealed_b_base.mp4");
    let damaged = write_concealed_b_frame_fixture(&files, &base, 8);
    let original = inspect(&damaged);
    let limits = playback_limits(4);
    let budget = bitrate_budget_for(original.duration, original.audio, OUTPUT_LIMIT).unwrap();
    assert!(policy::can_copy_video(&original, &limits, budget));

    // With frame-threaded decoding (`-threads 2`), FFmpeg's H.264 decoder can
    // race and return a concealed B-frame without `decode_error_flags`, letting
    // `copy_video` accept the damaged stream. Repeated checks catch that race.
    let copy_out = files.path("copy_out.mp4");
    File::create(&copy_out).unwrap();
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    for attempt in 0..15 {
        assert!(
            copy_video(
                &damaged,
                &copy_out,
                &original,
                OUTPUT_LIMIT,
                deadline,
                &mut || Ok(()),
            )
            .is_err(),
            "copy_video accepted concealed damaged B-frame on attempt {attempt}"
        );
    }

    let normal = files.prepare(&damaged).unwrap();
    assert_ne!(video_hash(&normal), video_hash(&damaged));
}

#[test]
fn damaged_video_over_ten_percent_and_truncated_video_are_refused() {
    let files = Fixture::new();
    let base = files.ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            &format!("{PICTURE}360x640:rate=30:duration=3"),
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=3",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            "900k",
            "-g",
            "1",
            "-c:a",
            "aac",
            "-b:a",
            "64000",
            "-movflags",
            "+faststart",
        ],
        "clean_base.mp4",
    );
    let whole = std::fs::read(&base).unwrap();

    // 1) Light corruption in 18 of 90 video packets (20% > 10%): H.264 error
    // concealment still produces 90/90 frames and FFmpeg 7+ exits 0 despite
    // `-max_error_rate 0.1`, so our strict frame verification must refuse it.
    let light_dmg = files.path("light_20pct.mp4");
    std::fs::write(&light_dmg, &whole).unwrap();
    corrupt_packets(&light_dmg, "v:0", 18, 8);
    assert!(
        prepare_normal_file(&light_dmg, 3, || Ok(())).is_err(),
        "20% lightly damaged video must be refused"
    );

    // 2) Contiguous 30% mdat corruption leaving moov intact.
    let mdat_dmg = files.path("mdat_30pct.mp4");
    std::fs::write(&mdat_dmg, &whole).unwrap();
    corrupt_mdat(&mdat_dmg, 3, 10);
    assert!(
        prepare_normal_file(&mdat_dmg, 3, || Ok(())).is_err(),
        "30% mdat-damaged video must be refused"
    );

    // 3) 50% damaged audio packets with clean video.
    let aud_dmg = files.path("audio_50pct.mp4");
    std::fs::write(&aud_dmg, &whole).unwrap();
    corrupt_packets(&aud_dmg, "a:0", 70, 32);
    assert!(
        prepare_normal_file(&aud_dmg, 3, || Ok(())).is_err(),
        "50% audio-damaged video must be refused"
    );

    // 4) Truncated file.
    let truncated = files.path("truncated.mp4");
    std::fs::write(&truncated, &whole[..whole.len() / 2]).unwrap();
    assert!(prepare_normal_file(&truncated, 3, || Ok(())).is_err());
}

#[test]
fn a_trimmed_video_with_hidden_leading_frames_is_accepted() {
    let files = Fixture::new();
    let source = files.source("360x640:rate=30", &["-b:v", "900k", "-g", "60"]);
    let source = source.to_str().unwrap();
    let trimmed = files.ffmpeg(&["-ss", "0.7", "-i", source, "-c", "copy"], "trimmed.mp4");
    let normal = files.prepare(&trimmed).unwrap();
    let (before, after) = (inspect(&trimmed), inspect(&normal));
    assert!((before.duration - after.duration).abs() < 0.1);
    // The file still holds what was trimmed; the copy that is sent must not.
    assert!(before.hidden_frames);
    assert!(!after.hidden_frames);
}

#[test]
fn unevenly_timed_video_is_encoded_at_a_steady_capped_rate() {
    let files = Fixture::new();
    for (timing, expected_cap) in [
        // Slow bursty screen recording (~22.5 fps avg): stays at its own average, not 30.
        ("select='lt(t,1)+not(mod(n,6))'", 25.0),
        // Still picture that changes at the end (~16.5 fps avg): stays near 16.5, not 30.
        ("select='lt(t,1)+gte(t,3.9)'", 20.0),
        // Very slow uneven slideshow (~12.7 fps avg): stays near 12.7, not 30.
        ("select='lt(t,0.5)+not(mod(n,12))'", 16.0),
        // 30 fps on average in uneven steps: stays at 30.
        (
            "select='not(mod(n,2))',setpts='(N/30+mod(N,2)*0.01)/TB'",
            30.5,
        ),
        // Over 30 fps on average in uneven steps (~45 fps): capped to 30.
        ("select='lt(t,2)+not(mod(n,2))'", 30.5),
    ] {
        // Larger than the limit, so that it is encoded.
        let picture = format!("{PICTURE}1080x1920:rate=60:duration=4,{timing}");
        let mut args = vec!["-f", "lavfi", "-i", &picture, "-fps_mode", "vfr"];
        args.extend([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ]);
        let source = files.ffmpeg(&args, "source.mp4");
        let before = inspect(&source);
        assert!(!before.even_timing, "{timing}");
        let normal = files.prepare(&source).unwrap();
        let after = inspect(&normal);
        let target = before.frame_rate.min(30.0);
        assert!(after.even_timing, "{timing}");
        assert!(
            after.frame_rate <= expected_cap && (after.frame_rate - target).abs() < 0.5,
            "{timing}: before={} target={} after={}",
            before.frame_rate,
            target,
            after.frame_rate
        );
        assert!((after.duration - before.duration).abs() < 0.2, "{timing}");
    }
}

#[test]
fn hdr_10bit_hlg_and_pq_convert_to_bt709_with_zscale_and_lut3d_fallback() {
    let files = Fixture::new();
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    let detected = detect_tone_map(deadline, &mut || Ok(()));
    assert!(
        detected.is_active(),
        "test FFmpeg should provide zscale or lut3d"
    );

    let sources = [
        // 10-bit HEVC HLG with full BT.2020 VUI + container tags.
        (
            "hevc10_hlg",
            "arib-std-b67",
            vec![
                "-c:v",
                "libx265",
                "-pix_fmt",
                "yuv420p10le",
                "-x265-params",
                "log-level=none:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc",
                "-color_primaries",
                "bt2020",
                "-color_trc",
                "arib-std-b67",
                "-colorspace",
                "bt2020nc",
                "-color_range",
                "tv",
            ],
        ),
        // 10-bit HEVC PQ (HDR10) with full BT.2020 VUI + mastering display/CLL
        // metadata (verifies SDR output strips HDR10 side data on both paths).
        (
            "hevc10_pq",
            "smpte2084",
            vec![
                "-c:v",
                "libx265",
                "-pix_fmt",
                "yuv420p10le",
                "-x265-params",
                "log-level=none:hdr10=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400",
                "-color_primaries",
                "bt2020",
                "-color_trc",
                "smpte2084",
                "-colorspace",
                "bt2020nc",
                "-color_range",
                "tv",
            ],
        ),
        // Full-range (pc) 10-bit HEVC HLG to exercise lut3d `in_range=full`.
        (
            "hevc10_hlg_full_range",
            "arib-std-b67",
            vec![
                "-c:v",
                "libx265",
                "-pix_fmt",
                "yuv420p10le",
                "-x265-params",
                "log-level=none:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc:range=full",
                "-color_primaries",
                "bt2020",
                "-color_trc",
                "arib-std-b67",
                "-colorspace",
                "bt2020nc",
                "-color_range",
                "pc",
            ],
        ),
        // 10-bit HEVC HLG carrying container transfer metadata without VUI
        // primaries (triggers zimg code 3074 if zscale omits output primaries).
        (
            "hevc10_hlg_unspec_primaries",
            "arib-std-b67",
            vec![
                "-c:v",
                "libx265",
                "-pix_fmt",
                "yuv420p10le",
                "-x265-params",
                "log-level=none",
                "-color_trc",
                "arib-std-b67",
                "-colorspace",
                "bt2020nc",
                "-color_range",
                "tv",
            ],
        ),
    ];

    for (name, transfer, codec_args) in sources {
        let input = format!("{PICTURE}360x640:rate=15:duration=1");
        let mut args = vec!["-f", "lavfi", "-i", &input];
        args.extend(codec_args);
        let source = files.ffmpeg(&args, &format!("{name}.mp4"));
        assert_eq!(inspect(&source).hdr_transfer(), Some(transfer), "{name}");

        let modes: Vec<(&str, Option<ToneMap>)> =
            vec![("default", None), ("lut3d_fallback", Some(ToneMap::Lut3d))];
        for (mode_label, override_mode) in modes {
            let bytes =
                prepare_normal_file_with(&source, 1, OUTPUT_LIMIT, override_mode, || Ok(()))
                    .unwrap_or_else(|e| panic!("{name} ({mode_label}) failed: {e:?}"));
            let out = files.path(&format!("{name}_{mode_label}.mp4"));
            std::fs::write(&out, bytes).unwrap();
            let report = ffprobe_json(
                &out,
                &[
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=codec_name,pix_fmt,color_range,color_space,color_transfer,color_primaries:stream_side_data",
                ],
            );
            let stream = &report["streams"][0];
            assert_eq!(stream["codec_name"], "h264", "{name} {mode_label}");
            assert_eq!(stream["pix_fmt"], "yuv420p", "{name} {mode_label}");
            assert_eq!(stream["color_range"], "tv", "{name} {mode_label}");
            assert_eq!(stream["color_space"], "bt709", "{name} {mode_label}");
            assert_eq!(stream["color_transfer"], "bt709", "{name} {mode_label}");
            assert_eq!(stream["color_primaries"], "bt709", "{name} {mode_label}");
            assert!(
                stream["side_data_list"].as_array().is_none_or(|list| {
                    list.iter().all(|d| {
                        !matches!(
                            d["side_data_type"].as_str(),
                            Some("Mastering display metadata" | "Content light level metadata")
                        )
                    })
                }),
                "{name} {mode_label} leaked HDR10 side data: {stream}"
            );
        }
    }
}
