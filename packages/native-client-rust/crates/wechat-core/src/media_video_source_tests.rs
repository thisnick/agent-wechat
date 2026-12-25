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

/// Overwrite `length` bytes in the middle of the video data.
fn damage(path: &Path, length: usize) {
    let mut bytes = std::fs::read(path).unwrap();
    let start = (bytes.len() - length) / 2;
    for byte in &mut bytes[start..start + length] {
        *byte ^= 0xff;
    }
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn slightly_damaged_video_is_encoded_whole() {
    let files = Fixture::new();
    // Within the limits, so this also covers the copy that finds the damage.
    let source = files.source(
        "360x640:rate=30",
        &["-b:v", "900k", "-maxrate", "900k", "-bufsize", "900k"],
    );
    damage(&source, 40);
    let normal = files.prepare(&source).unwrap();
    assert_ne!(video_hash(&normal), video_hash(&source));
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    let result = probe(&normal, true, Frames::Decoded, deadline, &mut || Ok(())).unwrap();
    assert!((result.duration - 2.0).abs() < 0.1);
}

#[test]
fn mostly_damaged_and_truncated_video_is_refused() {
    let files = Fixture::new();
    let source = files.source(
        "360x640:rate=30",
        &["-b:v", "900k", "-movflags", "+faststart"],
    );
    let whole = std::fs::read(&source).unwrap();
    damage(&source, whole.len() * 8 / 10);
    let damaged = prepare_normal_file(&source, 2, || Ok(()));
    assert!(damaged.is_err());
    std::fs::write(&source, &whole[..whole.len() / 2]).unwrap();
    assert!(prepare_normal_file(&source, 2, || Ok(())).is_err());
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
fn unevenly_timed_video_is_encoded_at_a_steady_rate() {
    let files = Fixture::new();
    for timing in [
        // A screen recording: 60 frames in the first second, then 10 a second.
        "select='lt(t,1)+not(mod(n,6))'",
        // 30 frames a second on average, in uneven steps.
        "select='not(mod(n,2))',setpts='(N/30+mod(N,2)*0.01)/TB'",
        // A still picture that changes once at the end.
        "select='lt(t,1)+gte(t,3.9)'",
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
        assert!(!inspect(&source).even_timing, "{timing}");
        let normal = files.prepare(&source).unwrap();
        let after = inspect(&normal);
        assert!((after.frame_rate - 30.0).abs() < 0.1, "{timing}");
        assert!((after.duration - inspect(&source).duration).abs() < 0.2);
    }
}

#[test]
fn hdr_video_becomes_standard_range() {
    let files = Fixture::new();
    let source = files.source(
        "360x640:rate=30",
        &[
            "-b:v",
            "900k",
            "-x264-params",
            "colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc",
        ],
    );
    assert_eq!(inspect(&source).hdr_transfer(), Some("arib-std-b67"));
    let normal = files.prepare(&source).unwrap();
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    let expected = if tone_mapping_available(deadline, &mut || Ok(())) {
        "bt709"
    } else {
        "arib-std-b67"
    };
    assert_eq!(inspect(&normal).color_transfer, expected);
}
