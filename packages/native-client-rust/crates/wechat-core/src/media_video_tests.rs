use super::*;
use serde_json::json;
use std::sync::{atomic::AtomicBool, Arc};
use wechat_media::inspect_video_container;

fn synthetic_video(muxer: &str, codec: &str, brand: Option<&str>) -> Vec<u8> {
    let dir = wechat_platform::private_tempdir("wechat-video-source-test-").unwrap();
    let path = dir.path().join("source.bin");
    let mut command = Command::new("ffmpeg");
    command.args([
        "-v",
        "error",
        "-nostdin",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=160x120:rate=5:duration=1",
        "-c:v",
        codec,
        "-threads",
        "1",
        "-f",
        muxer,
    ]);
    if let Some(brand) = brand {
        command.args(["-brand", brand]);
    }
    assert!(command.arg(&path).status().unwrap().success());
    std::fs::read(path).unwrap()
}

fn legacy_quicktime(mut source: Vec<u8>) -> Vec<u8> {
    // Removing the optional file-type box also shifts the actual sample
    // bytes. Correct the synthetic movie's chunk table to keep it playable.
    fn shift_chunk_offsets(boxes: &mut [u8], removed: u32) {
        let mut offset = 0;
        while offset < boxes.len() {
            let size = u32::from_be_bytes(boxes[offset..offset + 4].try_into().unwrap()) as usize;
            let current = &mut boxes[offset..offset + size];
            match &current[4..8] {
                b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                    shift_chunk_offsets(&mut current[8..], removed);
                }
                b"stco" => {
                    let count = u32::from_be_bytes(current[12..16].try_into().unwrap());
                    assert_eq!(current.len(), 16 + count as usize * 4);
                    for value in current[16..].chunks_exact_mut(4) {
                        let position = u32::from_be_bytes(value.try_into().unwrap());
                        value
                            .copy_from_slice(&position.checked_sub(removed).unwrap().to_be_bytes());
                    }
                }
                _ => {}
            }
            offset += size;
        }
    }
    assert_eq!(&source[4..8], b"ftyp");
    let removed = u32::from_be_bytes(source[..4].try_into().unwrap());
    source.drain(..removed as usize);
    shift_chunk_offsets(&mut source, removed);
    source
}

#[test]
fn movie_family_sources_prepare_playback_and_preserve_original_upload_bytes() {
    use wechat_protocol::media::{decrypt_cdn, MediaQuality, PreparedUpload};
    for (muxer, codec, brand, expected_type) in [
        ("mp4", "libx264", None, "video/mp4"),
        ("mov", "mjpeg", None, "video/quicktime"),
        ("3gp", "mpeg4", None, "video/3gpp"),
        ("3g2", "mpeg4", None, "video/3gpp2"),
        ("mov", "jpeg2000", Some("mjp2"), "video/mj2"),
    ] {
        let source = synthetic_video(muxer, codec, brand);
        let sources = if muxer == "mov" && brand.is_none() {
            vec![source.clone(), legacy_quicktime(source)]
        } else {
            vec![source]
        };
        for source in sources {
            assert_eq!(inspect_video_container(&source).unwrap(), expected_type);
            let source_hash = openssl::sha::sha256(&source);
            let source_file = super::super::PlainFile::write_with("wechat-video-test-", |out| {
                out.write_all(&source)?;
                Ok(())
            })
            .unwrap();
            let seconds = super::super::video_duration_file(&source_file, || Ok(())).unwrap();
            let normal = prepare_normal(&source, seconds, || Ok(())).unwrap();
            assert_eq!(inspect_video_container(&normal).unwrap(), "video/mp4");
            assert!(normal.len() <= OUTPUT_LIMIT);
            let thumbnail = super::super::video_thumbnail(&normal, || Ok(())).unwrap();
            assert_eq!(
                wechat_media::inspect_image(&thumbnail)
                    .unwrap()
                    .content_type,
                "image/jpeg"
            );
            assert_eq!(
                super::super::validate_media_bytes(super::super::MediaKind::Video, &source)
                    .unwrap()
                    .0,
                expected_type
            );
            let original = PreparedUpload::with_material(
                &source,
                MediaQuality::Video,
                "source",
                "filehelper",
                &[7; 16],
                "00112233445566778899aabbccddeeff",
            )
            .unwrap();
            assert_eq!(
                decrypt_cdn(&original.encrypted, &original.aes_key).unwrap(),
                source
            );
            assert_eq!(openssl::sha::sha256(&source), source_hash);
            assert_ne!(normal, source);
        }
    }
}

#[test]
fn movie_preparation_rejects_audio_only_and_other_containers() {
    let dir = wechat_platform::private_tempdir("wechat-video-reject-test-").unwrap();
    let audio = dir.path().join("audio.m4a");
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1",
            "-c:a",
            "aac",
        ])
        .arg(&audio)
        .status()
        .unwrap()
        .success());
    let source = std::fs::read(audio).unwrap();
    assert!(inspect_video_container(&source).is_ok());
    assert!(prepare_normal(&source, 1, || Ok(()))
        .unwrap_err()
        .to_string()
        .contains("video_stream_limit"));
    let avi = synthetic_video("avi", "mpeg4", None);
    assert!(prepare_normal(&avi, 1, || Ok(()))
        .unwrap_err()
        .to_string()
        .contains("invalid_video_source"));
    let source = synthetic_video("mov", "mjpeg", None);
    assert!(prepare_normal(&source[..source.len() / 2], 1, || Ok(())).is_err());
}

fn report() -> serde_json::Value {
    json!({"streams":[{"codec_type":"video","codec_name":"h264","pix_fmt":"yuv420p","width":640,"height":360,"duration":"6.000000","avg_frame_rate":"30/1","nb_read_frames":"180"}],"format":{"duration":"6.000000"}})
}

#[test]
fn normal_video_rejects_truncation_and_changed_format() {
    let mut value = report();
    assert!(parse_probe(
        &serde_json::to_vec(&value).unwrap(),
        true,
        Some(Frames::Decoded)
    )
    .is_ok());
    value["streams"][0]["nb_read_frames"] = json!("30");
    assert!(parse_probe(
        &serde_json::to_vec(&value).unwrap(),
        true,
        Some(Frames::Decoded)
    )
    .err()
    .unwrap()
    .to_string()
    .contains("incomplete"));
    for (key, invalid) in [
        ("codec_name", json!("hevc")),
        ("width", json!(1920)),
        ("avg_frame_rate", json!("0/0")),
    ] {
        let mut value = report();
        value["streams"][0][key] = invalid;
        assert!(parse_probe(
            &serde_json::to_vec(&value).unwrap(),
            true,
            Some(Frames::Decoded)
        )
        .is_err());
    }
}

#[test]
fn normal_video_sizes_and_bitrate_have_explicit_limits() {
    assert!(validate_input_length(wechat_media::MAX_VIDEO_SOURCE_BYTES as u64).is_ok());
    assert!(validate_input_length(wechat_media::MAX_VIDEO_SOURCE_BYTES as u64 + 1).is_err());
    assert!(validate_input_length(0).is_err());
    assert_eq!(bitrate_budget(6.0, true).unwrap(), 2_000_000);
    assert!(bitrate_budget(1200.0, true).unwrap() < 100_000);
    assert!(bitrate_budget(3600.0, true).is_err());
    assert!(bitrate_budget(f64::NAN, false).is_err());
    assert!(proc::read_pipe(&[1u8; 8][..], 7, Arc::new(AtomicBool::new(false))).is_err());
}

#[test]
fn playback_copies_have_the_official_client_size() {
    let dir = wechat_platform::private_tempdir("wechat-video-size-test-").unwrap();
    // The source, its duration, and the target playback dimensions.
    for (source, seconds, expected) in [
        ("1080x1440", 1, (960, 1280)),
        ("1080x1920", 1, (720, 1280)),
        ("1920x1080", 1, (1280, 720)),
        ("1440x1440", 1, (1280, 1280)),
        ("1000x1500", 1, (848, 1280)),
        ("720x960", 1, (720, 960)),
        ("464x848", 1, (464, 848)),
        ("1080x1440", 121, (720, 960)),
        ("1080x1920", 121, (544, 960)),
    ] {
        let path = dir.path().join("source.mp4");
        let input = format!("color=c=blue:size={source}:rate=1:duration={seconds}");
        assert!(Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
            .arg(input)
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let encoded = prepare_normal_file(&path, seconds, || Ok(())).unwrap();
        let output = dir.path().join("normal.mp4");
        std::fs::write(&output, encoded).unwrap();
        let deadline = Instant::now() + PREPARE_TIMEOUT;
        let probe = probe(&output, true, Frames::Decoded, deadline, &mut || Ok(())).unwrap();
        assert_eq!((probe.width, probe.height), expected, "{source} {seconds}s");
    }
}

#[test]
fn a_rotated_recording_keeps_its_display_orientation() {
    let dir = wechat_platform::private_tempdir("wechat-video-rotation-test-").unwrap();
    let plain = dir.path().join("plain.mp4");
    let source = dir.path().join("source.mp4");
    let ffmpeg = |args: &[&str], output: &Path| {
        assert!(Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin"])
            .args(args)
            .arg(output)
            .status()
            .unwrap()
            .success());
    };
    let input = "color=c=blue:size=1440x1080:rate=5:duration=1";
    ffmpeg(&["-f", "lavfi", "-i", input, "-pix_fmt", "yuv420p"], &plain);
    let plain = plain.to_str().unwrap();
    ffmpeg(
        &["-display_rotation", "90", "-i", plain, "-c", "copy"],
        &source,
    );
    let encoded = prepare_normal_file(&source, 1, || Ok(())).unwrap();
    let output = dir.path().join("normal.mp4");
    std::fs::write(&output, encoded).unwrap();
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    let probe = probe(&output, true, Frames::Decoded, deadline, &mut || Ok(())).unwrap();
    assert_eq!((probe.width, probe.height), (960, 1280));
}

#[test]
fn normal_video_cancellation_stops_running_encoder() {
    let mut command = Command::new("ffmpeg");
    command.args([
        "-v",
        "error",
        "-nostdin",
        "-re",
        "-f",
        "lavfi",
        "-i",
        "color=s=64x64:r=30",
        "-f",
        "null",
        "-",
    ]);
    let mut polls = 0;
    let start = Instant::now();
    let error = execute(command, None, start + Duration::from_secs(10), &mut || {
        polls += 1;
        ensure!(polls < 4, "cancelled_test_video");
        Ok(())
    })
    .unwrap_err();
    assert!(error.to_string().contains("cancelled_test_video"));
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn normal_video_process_stops_at_output_or_time_limit() {
    let dir = wechat_platform::private_tempdir("wechat-video-test-").unwrap();
    let output = dir.path().join("too-large.mp4");
    File::create(&output)
        .unwrap()
        .set_len(OUTPUT_LIMIT as u64 + 1)
        .unwrap();
    let mut command = Command::new("ffmpeg");
    command.args([
        "-v",
        "error",
        "-nostdin",
        "-re",
        "-f",
        "lavfi",
        "-i",
        "color=s=64x64:r=30",
        "-f",
        "null",
        "-",
    ]);
    let error = execute(
        command,
        Some(&output),
        Instant::now() + Duration::from_secs(10),
        &mut || Ok(()),
    )
    .unwrap_err();
    assert!(error.to_string().contains("media_encoder_output_limit"));
    let error = execute(
        Command::new("unused-after-deadline"),
        None,
        Instant::now(),
        &mut || Ok(()),
    )
    .unwrap_err();
    assert!(error.to_string().contains("media_encoder_timeout"));
}

#[test]
fn normal_video_encodes_full_video_and_audio_under_cap() {
    let dir = wechat_platform::private_tempdir("wechat-video-test-").unwrap();
    let source = dir.path().join("source.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1280x720:rate=18:duration=3",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=48000:duration=3",
            "-c:v",
            "libx264",
            "-threads",
            "2",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-t",
            "3",
            "-movflags",
            "+faststart",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let input = std::fs::read(&source).unwrap();
    let original_hash = openssl::sha::sha256(&input);
    let wrong_duration = prepare_normal(&input, 4, || Ok(())).unwrap_err();
    assert!(wrong_duration
        .to_string()
        .contains("video_duration_changed"));
    let encoded = prepare_normal(&input, 3, || Ok(())).unwrap();
    assert!(encoded.len() <= OUTPUT_LIMIT);
    assert_eq!(openssl::sha::sha256(&input), original_hash);
    let output = dir.path().join("normal.mp4");
    std::fs::write(&output, encoded).unwrap();
    let probe = probe(
        &output,
        true,
        Frames::Decoded,
        Instant::now() + PREPARE_TIMEOUT,
        &mut || Ok(()),
    )
    .unwrap();
    assert!((probe.duration - 3.0).abs() < 0.1);
    assert!(probe.audio);
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-xerror", "-i"])
        .arg(output)
        .args(["-f", "null", "-"])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn source_probe_ignores_phone_metadata_tracks_but_keeps_its_limits() {
    // The stream layout of an iPhone recording: HEVC video, AAC plus spatial
    // audio, and seven timed-metadata (`mebx`) data streams.
    let video = report()["streams"][0].clone();
    let aac = json!({"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":2});
    let spatial =
        json!({"codec_type":"audio","codec_name":"apple_apac","sample_rate":"48000","channels":4});
    let metadata = json!({"codec_type":"data","avg_frame_rate":"0/0"});
    let probe = |streams: Vec<serde_json::Value>| {
        let mut value = report();
        value["streams"] = serde_json::Value::Array(streams);
        parse_probe(
            &serde_json::to_vec(&value).unwrap(),
            false,
            Some(Frames::Decoded),
        )
    };
    let mut phone = vec![video.clone(), aac.clone(), spatial];
    phone.extend(std::iter::repeat_n(metadata.clone(), 7));
    assert!(probe(phone).unwrap().audio);
    // Decoded streams keep their limit of eight.
    let mut many_audio = vec![video.clone()];
    many_audio.extend(std::iter::repeat_n(aac, 8));
    assert!(probe(many_audio)
        .err()
        .unwrap()
        .to_string()
        .contains("video_stream_limit"));
    // And the report as a whole stays bounded.
    let mut many_data = vec![video];
    many_data.extend(std::iter::repeat_n(metadata, 32));
    assert!(probe(many_data)
        .err()
        .unwrap()
        .to_string()
        .contains("video_stream_limit"));
}

#[test]
fn normal_video_accepts_sources_with_cover_art_and_two_audio_tracks() {
    let dir = wechat_platform::private_tempdir("wechat-video-streams-test-").unwrap();
    let cover = dir.path().join("cover.jpg");
    let plain = dir.path().join("plain.mp4");
    let source = dir.path().join("source.mp4");
    let ffmpeg = |args: &[&str], output: &Path| {
        assert!(Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin"])
            .args(args)
            .arg(output)
            .status()
            .unwrap()
            .success());
    };
    ffmpeg(
        &["-f", "lavfi", "-i", "color=c=red:s=64x64", "-frames:v", "1"],
        &cover,
    );
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=10:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=48000:duration=1",
            "-map",
            "0",
            "-map",
            "1",
            "-map",
            "2",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ],
        &plain,
    );
    let plain = plain.to_str().unwrap();
    let cover = cover.to_str().unwrap();
    ffmpeg(
        &[
            "-i",
            plain,
            "-i",
            cover,
            "-map",
            "0",
            "-map",
            "1",
            "-c",
            "copy",
            "-disposition:v:1",
            "attached_pic",
        ],
        &source,
    );
    let input = std::fs::read(&source).unwrap();
    let encoded = prepare_normal(&input, 1, || Ok(())).unwrap();
    let output = dir.path().join("normal.mp4");
    std::fs::write(&output, encoded).unwrap();
    let probe = probe(
        &output,
        true,
        Frames::Decoded,
        Instant::now() + PREPARE_TIMEOUT,
        &mut || Ok(()),
    )
    .unwrap();
    assert!(probe.audio);
}

#[test]
fn normal_video_converts_full_range_sources_to_limited_range() {
    let dir = wechat_platform::private_tempdir("wechat-video-range-test-").unwrap();
    let source = dir.path().join("source.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=10:duration=1",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-color_range",
            "pc",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let input = std::fs::read(&source).unwrap();
    let encoded = prepare_normal(&input, 1, || Ok(())).unwrap();
    let output = dir.path().join("normal.mp4");
    std::fs::write(&output, encoded).unwrap();
    let report = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=pix_fmt,color_range",
            "-of",
            "json",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(report.status.success());
    let report: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["streams"][0]["pix_fmt"], "yuv420p");
    assert_ne!(report["streams"][0]["color_range"], "pc");
}
