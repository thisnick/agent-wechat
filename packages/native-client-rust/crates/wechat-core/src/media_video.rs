//! Normal video follows the official Linux client's size, frame rate and bitrate
//! rules (see [`policy`]). The rest is an owned encoding policy: keep the entire
//! video while fitting the legacy upload cap.
use anyhow::{ensure, Context, Result};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use wechat_error::codes;

#[path = "media_video_policy.rs"]
mod policy;
#[path = "media_video_proc.rs"]
mod proc;
use policy::{playback_limits, EncodePlan, PlaybackLimits, ToneMap, MAX_PLAYBACK_EDGE};
use proc::{run, run_with_limit, Reports, OUTPUT_LIMIT, REPORT_LIMIT};

const MAX_DAMAGE_FRACTION: f64 = 0.1;
const PREPARE_TIMEOUT: Duration = Duration::from_secs(300);

/// [`prepare_normal_file`] for a source held in memory.
#[cfg(test)]
pub(super) fn prepare_normal(
    input: &[u8],
    seconds: u32,
    mut cancelled: impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    use std::io::Write;
    cancelled()?;
    validate_input_length(input.len() as u64)?;
    wechat_media::inspect_video_container(input)?;
    let dir = wechat_platform::private_tempdir("wechat-video-")?;
    let source = dir.path().join("source.mp4");
    let mut file = wechat_platform::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&source)?;
    for chunk in input.chunks(1_048_576) {
        cancelled()?;
        file.write_all(chunk)?;
    }
    drop(file);
    prepare_normal_file(&source, seconds, cancelled)
}

/// Produce one MP4 with 8-bit H.264 and at most stereo 48 kHz AAC, no larger or
/// faster than [`policy`] allows. A source that already qualifies keeps its
/// encoded video; anything else is encoded. Inputs that cannot fit even 32kbps
/// video plus 64kbps audio are refused. A file-size stop is only a safety
/// guard: the frame count and video duration must still match before any bytes
/// are returned.
///
/// The source is a private file that FFprobe and FFmpeg read directly; it is
/// never loaded into memory.
pub(super) fn prepare_normal_file(
    source: &Path,
    seconds: u32,
    cancelled: impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    prepare_normal_file_with(source, seconds, OUTPUT_LIMIT, None, cancelled)
}

fn prepare_normal_file_with(
    source: &Path,
    seconds: u32,
    output_limit: usize,
    tone_map_override: Option<ToneMap>,
    mut cancelled: impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    cancelled()?;
    let length = std::fs::metadata(source)?.len();
    validate_input_length(length)?;
    wechat_media::inspect_video_reader(&mut File::open(source)?, length)?;
    ensure!((1..=3600).contains(&seconds), codes::VIDEO_DURATION_LIMIT);
    let deadline = Instant::now() + PREPARE_TIMEOUT;
    let dir = wechat_platform::private_tempdir("wechat-video-")?;
    let output = dir.path().join("normal.mp4");
    drop(
        wechat_platform::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&output)?,
    );
    let original = probe(source, false, Frames::Packets, deadline, &mut cancelled)?;
    ensure!(
        original.container_duration.ceil() as u32 == seconds,
        codes::VIDEO_DURATION_CHANGED
    );
    let limits = playback_limits(seconds);
    let budget = bitrate_budget_for(original.duration, original.audio, output_limit)?;
    let copied = policy::can_copy_video(&original, &limits, budget)
        && match copy_video(
            source,
            &output,
            &original,
            output_limit,
            deadline,
            &mut cancelled,
        ) {
            Ok(()) => true,
            // A damaged, unusual or oversized copy falls back to encoding.
            // A cancelled job stops here instead.
            Err(_) => {
                cancelled()?;
                false
            }
        };
    if !copied {
        // An oversized copy would trip the encoder's own size check.
        wechat_platform::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&output)?;
        encode_video(
            source,
            dir.path(),
            &output,
            &original,
            (&limits, budget, output_limit, tone_map_override),
            deadline,
            &mut cancelled,
        )?;
    }
    cancelled()?;
    let mut bytes = Vec::new();
    File::open(&output)?
        .take(output_limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= output_limit,
        codes::MEDIA_ENCODER_OUTPUT_LIMIT
    );
    cancelled()?;
    Ok(bytes)
}

/// FFmpeg reading one private file, with every other input refused.
fn ffmpeg(source: &Path, strict: bool) -> Command {
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y"]);
    if strict {
        command.arg("-xerror");
    }
    command.args([
        "-max_alloc",
        "67108864",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        "mov",
        "-enable_drefs",
        "0",
        "-use_absolute_path",
        "0",
        "-threads",
        // Strict checks decode single-threaded: FFmpeg's frame-threaded H.264
        // decoder can return a concealed frame before error resilience sets
        // `decode_error_flags`, letting `-xerror` miss a damaged B-frame.
        if strict { "1" } else { "2" },
        "-filter_threads",
        "1",
        "-i",
    ]);
    command.arg(source);
    command
}

/// The streams a playback copy has, without the source's global, per-stream
/// or chapter metadata.
const STREAM_OPTIONS: &[&str] = &[
    "-map",
    // `V` skips attached pictures (cover art), which FFmpeg lists as video.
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
];
const AUDIO_BITRATE: u64 = 64_000;
const AUDIO_OPTIONS: &[&str] = &["-c:a", "aac", "-b:a", "64000", "-ac", "2", "-ar", "48000"];

/// Rewrite the container around the source's own video, which removes its
/// container and stream metadata (a phone records the location there), check
/// that the final file fits the upload cap, then decode the result strictly so
/// a damaged stream is encoded instead. Cameras can also write metadata between
/// the frames, in H.264's SEI units (type 6).
fn copy_video(
    source: &Path,
    output: &Path,
    original: &VideoProbe,
    output_limit: usize,
    deadline: Instant,
    cancelled: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    let mut command = ffmpeg(source, true);
    command
        .args(STREAM_OPTIONS)
        .args(["-c:v", "copy", "-bsf:v", "filter_units=remove_types=6"]);
    if original.copy_audio {
        command.args(["-c:a", "copy"]);
    } else {
        command
            .args(AUDIO_OPTIONS)
            .arg("-t")
            .arg(format!("{:.9}", original.duration));
    }
    command
        .args(["-movflags", "+faststart", "-fs"])
        .arg((output_limit + 1).to_string())
        .args(["-f", "mp4"])
        .arg(output);
    run_with_limit(
        command,
        Some(output),
        output_limit,
        Reports::Refused,
        deadline,
        cancelled,
    )?;
    let length = std::fs::metadata(output)?.len();
    ensure!(
        length > 0 && length <= output_limit as u64,
        codes::MEDIA_ENCODER_OUTPUT_LIMIT
    );
    let copied = probe(output, true, Frames::Packets, deadline, cancelled)?;
    check_duration(original, &copied)?;
    let mut decode = ffmpeg(output, true);
    decode.args(["-f", "null", "-"]);
    execute(decode, None, deadline, cancelled)?;
    Ok(())
}

/// Encode the source. A few damaged frames are concealed or skipped, as players
/// do; when FFmpeg reports decode errors, a strict probe verifies that at most
/// a tenth of the video or audio frames were damaged.
fn encode_video(
    source: &Path,
    work_dir: &Path,
    output: &Path,
    original: &VideoProbe,
    (limits, budget, output_limit, tone_map_override): (
        &PlaybackLimits,
        u64,
        usize,
        Option<ToneMap>,
    ),
    deadline: Instant,
    cancelled: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    let tone_map = if original.hdr_transfer().is_some() {
        tone_map_override.unwrap_or_else(|| detect_tone_map(deadline, cancelled))
    } else {
        ToneMap::None
    };
    let EncodePlan {
        filter,
        video_bitrate,
    } = policy::encode_plan(original, limits, budget, tone_map);
    let (source_path, output_path) = if let Some(transfer) = original
        .hdr_transfer()
        .filter(|_| tone_map == ToneMap::Lut3d)
    {
        policy::write_hdr_lut(&work_dir.join(policy::HDR_LUT_FILENAME), transfer)?;
        (make_absolute(source)?, make_absolute(output)?)
    } else {
        (source.to_path_buf(), output.to_path_buf())
    };
    let mut command = ffmpeg(&source_path, false);
    if tone_map == ToneMap::Lut3d {
        command.current_dir(work_dir);
    }
    command
        .args(STREAM_OPTIONS)
        .args(["-max_error_rate", "0.1", "-vf"])
        // Full-range sources (yuvj420p or color_range=pc) keep their range
        // through the encoder on FFmpeg 7 and later unless the filter converts
        // it, and the result would fail the yuv420p check below.
        .arg(filter)
        .args(["-c:v", "libx264", "-preset", "fast", "-profile:v", "main"])
        // Level 3.1 ends at 1280x720. A 3:4 or square video needs more.
        .args(["-level:v", "4.0", "-pix_fmt", "yuv420p", "-threads", "2"]);
    if tone_map.is_active() {
        command.args([
            "-color_range",
            "tv",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
        ]);
    }
    command
        .arg("-b:v")
        .arg(video_bitrate.to_string())
        .args(["-maxrate", &video_bitrate.to_string(), "-bufsize"])
        .arg((video_bitrate * 2).to_string())
        .args(AUDIO_OPTIONS)
        .arg("-t")
        .arg(format!("{:.9}", original.duration))
        .args(["-movflags", "+faststart", "-fs"])
        .arg((output_limit + 1).to_string())
        .args(["-f", "mp4"])
        .arg(&output_path);
    let outcome = run_with_limit(
        command,
        Some(output),
        output_limit,
        Reports::Ignored,
        deadline,
        cancelled,
    )?;
    let encoded = probe(output, true, Frames::Decoded, deadline, cancelled)?;
    check_duration(original, &encoded)?;
    if outcome.had_stderr {
        verify_source_damage(source, original, deadline, cancelled)?;
    }
    Ok(())
}

fn make_absolute(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

/// Count undamaged decoded frames in one source stream using `-err_detect explode`.
fn count_undamaged_frames(
    source: &Path,
    stream_spec: &str,
    deadline: Instant,
    cancelled: &mut impl FnMut() -> Result<()>,
) -> Result<u64> {
    let mut command = Command::new("ffprobe");
    command
        .args([
            "-v",
            "error",
            "-err_detect",
            "explode",
            "-max_alloc",
            "67108864",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov",
            "-enable_drefs",
            "0",
            "-use_absolute_path",
            "0",
            "-threads",
            "1",
            "-select_streams",
            stream_spec,
            "-count_frames",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "json",
        ])
        .arg(source);
    let outcome = run(command, None, Reports::Ignored, deadline, cancelled)?;
    ensure!(
        outcome.stdout.len() <= REPORT_LIMIT,
        codes::MEDIA_PROBE_OUTPUT_LIMIT
    );
    let report: serde_json::Value =
        serde_json::from_slice(&outcome.stdout).context(codes::MEDIA_ENCODER_FAILED)?;
    Ok(report["streams"]
        .as_array()
        .and_then(|streams| streams.first())
        .and_then(|stream| stream["nb_read_frames"].as_str()?.parse::<u64>().ok())
        .unwrap_or(0))
}

/// FFmpeg 7+ no longer enforces `-max_error_rate` reliably, and error
/// concealment can hide light corruption behind full frame counts. When the
/// encoder saw decode errors, count undamaged frames in the source video (and
/// first audio stream, if present) with `-err_detect explode` and refuse
/// sources with more than 10% damaged frames.
fn verify_source_damage(
    source: &Path,
    original: &VideoProbe,
    deadline: Instant,
    cancelled: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    let undamaged_video = count_undamaged_frames(source, "V:0", deadline, cancelled)?;
    let expected_video = (original.duration * original.frame_rate).round();
    let min_video = (expected_video * (1.0 - MAX_DAMAGE_FRACTION))
        .floor()
        .max(1.0);
    ensure!(
        undamaged_video as f64 >= min_video,
        codes::MEDIA_ENCODER_FAILED
    );
    if original.audio {
        let undamaged_audio = count_undamaged_frames(source, "a:0", deadline, cancelled)?;
        let expected_audio = original.audio_packets.unwrap_or(0) as f64;
        let min_audio = (expected_audio * (1.0 - MAX_DAMAGE_FRACTION))
            .floor()
            .max(1.0);
        ensure!(
            undamaged_audio as f64 >= min_audio,
            codes::MEDIA_ENCODER_FAILED
        );
    }
    Ok(())
}

fn check_duration(original: &VideoProbe, prepared: &VideoProbe) -> Result<()> {
    let tolerance = (2.0 / original.frame_rate)
        .max(2.0 / prepared.frame_rate)
        .max(0.1);
    ensure!(
        (prepared.duration - original.duration).abs() <= tolerance
            && prepared.audio == original.audio,
        codes::VIDEO_ENCODER_DURATION_MISMATCH
    );
    Ok(())
}

fn has_ffmpeg_filter(
    filter: &str,
    deadline: Instant,
    cancelled: &mut impl FnMut() -> Result<()>,
) -> bool {
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-h", &format!("filter={filter}")]);
    run(command, None, Reports::Ignored, deadline, cancelled)
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(&format!("Filter {filter}")))
}

/// Detect how FFmpeg here can convert HDR: prefer `zscale` + `tonemap` (zimg),
/// otherwise fall back to FFmpeg's built-in `lut3d` filter.
fn detect_tone_map(deadline: Instant, cancelled: &mut impl FnMut() -> Result<()>) -> ToneMap {
    if has_ffmpeg_filter("zscale", deadline, cancelled)
        && has_ffmpeg_filter("tonemap", deadline, cancelled)
    {
        ToneMap::Zscale
    } else if has_ffmpeg_filter("lut3d", deadline, cancelled) {
        ToneMap::Lut3d
    } else {
        ToneMap::None
    }
}

fn validate_input_length(length: u64) -> Result<()> {
    ensure!(
        length > 0 && length <= wechat_media::MAX_VIDEO_SOURCE_BYTES as u64,
        codes::MEDIA_SOURCE_LIMIT
    );
    Ok(())
}

#[cfg(test)]
fn bitrate_budget(duration: f64, audio: bool) -> Result<u64> {
    bitrate_budget_for(duration, audio, OUTPUT_LIMIT)
}

fn bitrate_budget_for(duration: f64, audio: bool, output_limit: usize) -> Result<u64> {
    ensure!(
        duration.is_finite() && duration > 0.0 && duration <= 3600.0,
        codes::VIDEO_DURATION_LIMIT
    );
    let total = (output_limit as f64 * 8.0 * 0.8 / duration).floor() as u64;
    let video = total.saturating_sub(if audio { AUDIO_BITRATE } else { 0 });
    ensure!(video >= 32_000, codes::NORMAL_VIDEO_SIZE_LIMIT);
    Ok(video.min(2_000_000))
}

pub(crate) struct VideoProbe {
    pub(crate) duration: f64,
    container_duration: f64,
    pub(crate) frame_rate: f64,
    pub(crate) audio: bool,
    audio_packets: Option<u64>,
    pub(crate) width: u64,
    pub(crate) height: u64,
    pub(crate) codec: String,
    /// The video stream's rate, else the file's; the maximum when neither is known.
    video_bitrate: u64,
    color_range: String,
    color_transfer: String,
    plain_h264: bool,
    /// The audio can be copied, or there is none.
    copy_audio: bool,
    /// The frames are evenly spaced, so the average rate describes them all.
    even_timing: bool,
    /// The file holds frames it does not show, as after a trim without encoding.
    hidden_frames: bool,
}

impl VideoProbe {
    fn hdr_transfer(&self) -> Option<&str> {
        Some(self.color_transfer.as_str()).filter(|name| policy::is_hdr_transfer(name))
    }
}

/// How [`probe`] checks that a file holds the video it advertises.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Frames {
    /// Read the packets, which finds a truncated file without decoding it. For
    /// a source, which is decoded once anyway when it is prepared.
    Packets,
    /// Decode every frame. For a file the encoder wrote.
    Decoded,
}

fn parse_probe(bytes: &[u8], normal: bool, frames: Option<Frames>) -> Result<VideoProbe> {
    ensure!(bytes.len() <= REPORT_LIMIT, codes::MEDIA_PROBE_OUTPUT_LIMIT);
    let result: serde_json::Value =
        serde_json::from_slice(bytes).context(codes::MEDIA_PROBE_FAILED)?;
    let streams = result["streams"]
        .as_array()
        .context(codes::MEDIA_PROBE_FAILED)?;
    // Phone recordings carry timed-metadata tracks (an iPhone MOV has several
    // `mebx` data streams) that are never decoded or encoded: the playback copy
    // maps one video and one audio stream and drops data and subtitles. Only
    // video and audio count toward the limit; the total stays bounded so the
    // probe report does too.
    ensure!(streams.len() <= 32, codes::VIDEO_STREAM_LIMIT);
    ensure!(
        streams
            .iter()
            .filter(|s| matches!(s["codec_type"].as_str(), Some("video" | "audio")))
            .count()
            <= 8,
        codes::VIDEO_STREAM_LIMIT
    );
    // Cover art is a one-frame video stream marked as an attached picture; it is
    // not encoded, so it does not count as the source's video.
    let videos: Vec<_> = streams
        .iter()
        .filter(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
        .collect();
    let audios: Vec<_> = streams
        .iter()
        .filter(|s| s["codec_type"] == "audio")
        .collect();
    // A source may have several audio tracks; only the first is encoded, so
    // the playback copy still has at most one.
    ensure!(
        videos.len() == 1 && (!normal || audios.len() <= 1),
        codes::VIDEO_STREAM_LIMIT
    );
    let video = videos[0];
    let width = video["width"].as_u64().context(codes::MEDIA_PROBE_FAILED)?;
    let height = video["height"]
        .as_u64()
        .context(codes::MEDIA_PROBE_FAILED)?;
    ensure!(
        (2..=8192).contains(&width) && (2..=8192).contains(&height) && width * height <= 16_777_216,
        codes::VIDEO_DIMENSION_LIMIT
    );
    let number = |value: &serde_json::Value| -> Result<f64> {
        let n = value
            .as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .context(codes::MEDIA_PROBE_FAILED)?;
        ensure!(n.is_finite() && n > 0.0, codes::MEDIA_PROBE_FAILED);
        Ok(n)
    };
    let container_duration = number(&result["format"]["duration"])?;
    let duration = match video["duration"].as_str() {
        Some(_) => number(&video["duration"])?,
        None => container_duration,
    };
    ensure!(
        duration <= 3600.0 && container_duration <= 3600.05,
        codes::VIDEO_DURATION_LIMIT
    );
    let rate = |value: &serde_json::Value| -> Result<f64> {
        let (numerator, denominator) = value
            .as_str()
            .and_then(|s| s.split_once('/'))
            .context(codes::MEDIA_PROBE_FAILED)?;
        Ok(numerator
            .parse::<f64>()
            .context(codes::MEDIA_PROBE_FAILED)?
            / denominator
                .parse::<f64>()
                .context(codes::MEDIA_PROBE_FAILED)?)
    };
    let frame_rate = rate(&video["avg_frame_rate"])?;
    ensure!(
        frame_rate.is_finite() && (1.0 / 3600.0..=1000.0).contains(&frame_rate),
        codes::VIDEO_FRAME_RATE_LIMIT
    );
    let mut hidden_frames = false;
    if let Some(counted) = frames {
        let key = match counted {
            Frames::Packets => "nb_read_packets",
            Frames::Decoded => "nb_read_frames",
        };
        let frames = video[key]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .context(codes::MEDIA_PROBE_FAILED)?;
        ensure!(
            frames > 0 && frames <= 3_600_000,
            codes::VIDEO_FRAME_COUNT_LIMIT
        );
        // Reading/decoding every frame prevents a muxer's unchanged duration
        // from disguising early termination at the file-size guard. A trimmed
        // video keeps packets outside its shown range, so more are accepted.
        let excess = frames as f64 / frame_rate - duration;
        let tolerance = (2.0 / frame_rate).max(0.1);
        ensure!(
            excess >= -tolerance && (counted == Frames::Packets || excess <= tolerance),
            codes::VIDEO_ENCODER_INCOMPLETE
        );
        hidden_frames = excess > tolerance;
    }
    if normal {
        validate_normal_streams(video, audios.first().copied(), width, height, frame_rate)?;
    }
    let bitrate = |value: &serde_json::Value| {
        let rate = value["bit_rate"].as_str()?.parse::<u64>().ok()?;
        (rate > 0).then_some(rate)
    };
    Ok(VideoProbe {
        duration,
        container_duration,
        frame_rate,
        audio: !audios.is_empty(),
        audio_packets: audios
            .first()
            .and_then(|audio| audio["nb_read_packets"].as_str()?.parse::<u64>().ok()),
        width,
        height,
        codec: video["codec_name"].as_str().unwrap_or_default().to_owned(),
        video_bitrate: bitrate(video)
            .or_else(|| bitrate(&result["format"]))
            .unwrap_or(u64::MAX),
        color_range: video["color_range"].as_str().unwrap_or_default().to_owned(),
        color_transfer: video["color_transfer"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        plain_h264: policy::is_plain_h264(video),
        copy_audio: audios
            .first()
            .is_none_or(|audio| policy::can_copy_audio(audio, duration)),
        even_timing: rate(&video["r_frame_rate"])
            .is_ok_and(|base| (base - frame_rate).abs() <= frame_rate / 500.0),
        hidden_frames,
    })
}

fn validate_normal_streams(
    video: &serde_json::Value,
    audio: Option<&serde_json::Value>,
    width: u64,
    height: u64,
    frame_rate: f64,
) -> Result<()> {
    ensure!(
        video["codec_name"] == "h264"
            && video["pix_fmt"] == "yuv420p"
            && width <= MAX_PLAYBACK_EDGE
            && height <= MAX_PLAYBACK_EDGE
            && width.is_multiple_of(2)
            && height.is_multiple_of(2)
            && frame_rate <= 30.01,
        codes::NORMAL_VIDEO_FORMAT
    );
    if let Some(audio) = audio {
        ensure!(
            audio["codec_name"] == "aac"
                && audio["sample_rate"]
                    .as_str()
                    .and_then(|rate| rate.parse::<u32>().ok())
                    .is_some_and(|rate| rate <= 48_000)
                && matches!(audio["channels"].as_u64(), Some(1 | 2)),
            codes::NORMAL_VIDEO_FORMAT
        );
    }
    Ok(())
}

pub(crate) fn probe(
    path: &Path,
    normal: bool,
    frames: Frames,
    deadline: Instant,
    cancelled: &mut impl FnMut() -> Result<()>,
) -> Result<VideoProbe> {
    // Inspect shape before full decoding, so an oversized advertised frame is
    // refused before the frame-count pass starts its decoder work.
    for count_frames in [false, true] {
        let mut command = Command::new("ffprobe");
        command.args([
            "-v",
            "error",
            "-max_alloc",
            "67108864",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov",
            "-enable_drefs",
            "0",
            "-use_absolute_path",
            "0",
            "-threads",
            "1",
            "-show_entries",
            "stream=codec_name,codec_type,profile,level,pix_fmt,width,height,duration,bit_rate,avg_frame_rate,r_frame_rate,nb_read_frames,nb_read_packets,sample_rate,channels,sample_aspect_ratio,field_order,color_range,color_transfer:stream_disposition=attached_pic:stream_side_data=side_data_type,displaymatrix,rotation:format=duration,bit_rate",
            "-of",
            "json",
        ]);
        if count_frames {
            command.arg(match frames {
                Frames::Packets => "-count_packets",
                Frames::Decoded => "-count_frames",
            });
        }
        command.arg(path);
        // FFprobe reports damage in a source that the encoder can conceal. A
        // file the encoder wrote must have none.
        let reports = if normal || frames == Frames::Decoded {
            Reports::Refused
        } else {
            Reports::Ignored
        };
        let bytes = run(command, None, reports, deadline, cancelled)?.stdout;
        if count_frames {
            return parse_probe(&bytes, normal, Some(frames));
        }
        parse_probe(&bytes, normal, None)?;
    }
    unreachable!("full frame-count pass returns above")
}

pub(crate) fn execute(
    command: Command,
    output: Option<&Path>,
    deadline: Instant,
    cancelled: &mut impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    Ok(run(command, output, Reports::Refused, deadline, cancelled)?.stdout)
}

#[cfg(test)]
#[path = "media_video_source_tests.rs"]
mod source_tests;

#[cfg(test)]
#[path = "media_video_tests.rs"]
mod tests;
