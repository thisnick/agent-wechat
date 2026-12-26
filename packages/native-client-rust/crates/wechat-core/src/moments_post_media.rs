//! Preparing a post's photos and video before they are uploaded, as the
//! official Linux 4.1.13.26 client prepares them.
//!
//! A photo (JPEG, PNG or BMP) is decoded with its EXIF orientation applied,
//! flattened onto white, scaled down (never up) to fit 1440×1080, or 1080×1440
//! when taller than wide, or to a longest edge of 10 800 for a long image
//! (wider than 10:1 or taller than 1:10), and always written again as a JPEG
//! without its EXIF data. The quality search follows the official client:
//! quality 100 when that is under 200 KiB (100 KiB for a long image),
//! otherwise 80 down to 30 until the file is at most 10 MiB (20 MiB).
//!
//! A video must last more than 1 and at most 30 seconds. It is always
//! transcoded, as the official client does, to HEVC in an MP4 (fitting
//! 1280×720, or 720×1280 when taller than wide, never scaled up, each side a
//! multiple of 16, at most 30 frames per second, at most 1 670 kbps) with
//! stereo AAC at 72 kbps, and its first frame becomes the cover, fitted to
//! 1280×1280 and written as a JPEG starting at quality 70. The FFmpeg and
//! FFprobe runs use the media module's hardened invocation, which reads MP4,
//! MOV and 3GP containers only.
use crate::media::video::{execute, probe, Frames};
use anyhow::{ensure, Result};
use image::{DynamicImage, ImageDecoder, ImageFormat};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use wechat_error::codes;

const KIB: usize = 1024;
const MIB: usize = 1024 * 1024;
/// The official client refuses decoded pixel buffers of 2 GiB or more; this
/// daemon allows a quarter of that.
const MAX_DECODE_BYTES: u64 = 512 * MIB as u64;
/// The shorter and longer edge a normal photo fits within.
const PHOTO_BOX: (u32, u32) = (1080, 1440);
/// The longest edge of a long photo.
const LONG_EDGE: u32 = 10_800;
/// The aspect ratio past which a photo is long.
const LONG_RATIO: f32 = 10.0;
/// The box a video's cover fits within.
const COVER_BOX: u32 = 1280;
/// The video box: shorter and longer edge.
const VIDEO_BOX: (u32, u32) = (720, 1280);
const MAX_VIDEO_BITRATE: u64 = 1_670_000;
const AUDIO_BITRATE: u64 = 72_000;
const MIN_SECONDS: f64 = 1.0;
const MAX_SECONDS: f64 = 30.0;
const VIDEO_TIMEOUT: Duration = Duration::from_secs(300);

/// A photo ready to upload.
pub(crate) struct PreparedPhoto {
    pub(crate) jpeg: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// A video ready to upload, with its cover.
pub(crate) struct PreparedVideo {
    pub(crate) mp4: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) cover: Vec<u8>,
}

/// The JPEG quality search's limits: below `small` quality 100 is kept, and
/// the result may be at most `limit`.
struct Search {
    start: u8,
    small: usize,
    limit: usize,
}

const PHOTO_SEARCH: Search = Search {
    start: 80,
    small: 200 * KIB,
    limit: 10 * MIB,
};
const LONG_PHOTO_SEARCH: Search = Search {
    start: 80,
    small: 100 * KIB,
    limit: 20 * MIB,
};
const COVER_SEARCH: Search = Search {
    start: 70,
    small: 200 * KIB,
    limit: wechat_protocol::moments::MAX_SNS_COVER_BYTES,
};

fn unsupported() -> anyhow::Error {
    anyhow::anyhow!(codes::MOMENT_POST_MEDIA_UNSUPPORTED)
}

/// Decode a JPEG, PNG or BMP with its EXIF orientation applied.
fn decode(source: &[u8], formats: &[ImageFormat]) -> Result<DynamicImage> {
    let format = image::guess_format(source).map_err(|_| unsupported())?;
    ensure!(
        formats.contains(&format),
        codes::MOMENT_POST_MEDIA_UNSUPPORTED
    );
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(source), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| unsupported())?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(|error| match error {
        image::ImageError::Limits(_) => anyhow::anyhow!(codes::MOMENT_POST_MEDIA_TOO_LARGE),
        _ => unsupported(),
    })?;
    image.apply_orientation(orientation);
    ensure!(
        image.width() > 0 && image.height() > 0,
        codes::MOMENT_POST_MEDIA_UNSUPPORTED
    );
    Ok(image)
}

/// The size that fits `width`×`height` within `max_width`×`max_height`,
/// keeping the aspect ratio and never scaling up.
fn fit(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    let scale = (f64::from(max_width) / f64::from(width))
        .min(f64::from(max_height) / f64::from(height))
        .min(1.0);
    let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (scaled(width), scaled(height))
}

/// Scale down to `size` and flatten transparency onto white.
fn flatten(image: &DynamicImage, size: (u32, u32)) -> image::RgbImage {
    let resized = if size == (image.width(), image.height()) {
        image.clone()
    } else {
        image.resize_exact(size.0, size.1, image::imageops::FilterType::Lanczos3)
    };
    let rgba = resized.to_rgba8();
    let mut rgb = image::RgbImage::new(rgba.width(), rgba.height());
    for (out, pixel) in rgb.pixels_mut().zip(rgba.pixels()) {
        let [r, g, b, a] = pixel.0;
        let over = |c: u8| ((u16::from(c) * u16::from(a) + 255 * (255 - u16::from(a))) / 255) as u8;
        *out = image::Rgb([over(r), over(g), over(b)]);
    }
    rgb
}

fn encode(rgb: &image::RgbImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(rgb)?;
    Ok(out)
}

/// The official quality search: quality 100 when small enough, otherwise the
/// first quality from `start` down to 30 in steps of 10 whose file fits the
/// limit. A pass that barely shrinks the source (over 90% of its size) and is
/// small takes quality 100 instead, as the official client does.
fn search(rgb: &image::RgbImage, source_len: usize, search: &Search) -> Result<Vec<u8>> {
    let best = encode(rgb, 100)?;
    if best.len() < search.small {
        return Ok(best);
    }
    for quality in (30..=search.start).rev().step_by(10) {
        let out = encode(rgb, quality)?;
        if out.len() as f64 / source_len.max(1) as f64 > 0.9 && out.len() <= search.small {
            return Ok(best);
        }
        if out.len() <= search.limit {
            return Ok(out);
        }
    }
    anyhow::bail!(codes::MOMENT_POST_MEDIA_TOO_LARGE)
}

/// Prepare one photo of a post from its source bytes.
pub(crate) fn prepare_photo(source: &[u8]) -> Result<PreparedPhoto> {
    let image = decode(
        source,
        &[ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::Bmp],
    )?;
    let (width, height) = (image.width(), image.height());
    let ratio = width as f32 / height as f32;
    let long = !(1.0 / LONG_RATIO..=LONG_RATIO).contains(&ratio);
    let size = if long {
        fit(width, height, LONG_EDGE, LONG_EDGE)
    } else if width >= height {
        fit(width, height, PHOTO_BOX.1, PHOTO_BOX.0)
    } else {
        fit(width, height, PHOTO_BOX.0, PHOTO_BOX.1)
    };
    let rgb = flatten(&image, size);
    let limits = if long {
        &LONG_PHOTO_SEARCH
    } else {
        &PHOTO_SEARCH
    };
    let jpeg = search(&rgb, source.len(), limits)?;
    Ok(PreparedPhoto {
        jpeg,
        width: size.0,
        height: size.1,
    })
}

/// Whether FFmpeg here has the `libx265` encoder a Moments video needs (the
/// official client sends HEVC). A found encoder is remembered; a missing one
/// is asked again next time, in case FFmpeg was replaced.
pub(super) fn hevc_encoder_available() -> bool {
    static FOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if FOUND.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-encoders"]);
    // Bounded like any other FFmpeg run here.
    let found = execute(
        command,
        None,
        Instant::now() + Duration::from_secs(10),
        &mut || Ok(()),
    )
    .is_ok_and(|out| {
        String::from_utf8_lossy(&out)
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some("libx265"))
    });
    FOUND.store(found, std::sync::atomic::Ordering::Relaxed);
    found
}

/// FFmpeg's input options in the media module's hardened form.
fn ffmpeg(source: &Path) -> Command {
    let mut command = Command::new("ffmpeg");
    command.args([
        "-v",
        "error",
        "-nostdin",
        "-y",
        "-xerror",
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
        "2",
        "-filter_threads",
        "1",
        "-i",
    ]);
    command.arg(source);
    command
}

/// The video filter: fit the box for its orientation without scaling up, then
/// round each side down to a multiple of 16, and cap the frame rate at 30.
fn video_filter(frame_rate: f64) -> String {
    let (short, long) = VIDEO_BOX;
    let mut filter = format!(
        "scale=w='if(gte(iw,ih),min({long},iw),min({short},iw))':h='if(gte(iw,ih),min({short},ih),min({long},ih))'\
         :force_original_aspect_ratio=decrease,scale=w='max(16,trunc(iw/16)*16)':h='max(16,trunc(ih/16)*16)',setsar=1"
    );
    if frame_rate > 30.01 {
        filter.push_str(",fps=30");
    }
    filter
}

/// Prepare a post's video from a private source file: check its length,
/// transcode it and take its cover.
pub(crate) fn prepare_video(source: &Path) -> Result<PreparedVideo> {
    let deadline = Instant::now() + VIDEO_TIMEOUT;
    let mut cancelled = || Ok(());
    let length = std::fs::metadata(source)?.len();
    ensure!(
        length > 0 && length <= wechat_media::MAX_VIDEO_SOURCE_BYTES as u64,
        codes::MOMENT_POST_MEDIA_TOO_LARGE
    );
    // Check the container's own bytes before FFprobe and FFmpeg read the
    // file, as the chat video path does.
    wechat_media::inspect_video_reader(&mut std::fs::File::open(source)?, length)
        .map_err(|error| error.context(codes::MOMENT_POST_MEDIA_UNSUPPORTED))?;
    let original = probe(source, false, Frames::Packets, deadline, &mut cancelled)
        .map_err(|error| error.context(codes::MOMENT_POST_MEDIA_UNSUPPORTED))?;
    ensure!(
        original.duration > MIN_SECONDS && original.duration <= MAX_SECONDS,
        codes::MOMENT_POST_VIDEO_DURATION
    );
    let dir = wechat_platform::private_tempdir("wechat-moments-video-")?;
    let output = dir.path().join("post.mp4");
    // The source's overall rate bounds the video's, as the official client
    // keeps the lower of its target and the source's rate.
    let source_rate = (length as f64 * 8.0 / original.duration) as u64;
    let video_rate = source_rate.clamp(100_000, MAX_VIDEO_BITRATE);
    let mut command = ffmpeg(source);
    command
        .args(["-map", "0:V:0", "-map", "0:a:0?", "-map_metadata", "-1"])
        .args(["-map_chapters", "-1", "-sn", "-dn", "-vf"])
        .arg(video_filter(original.frame_rate))
        .args(["-c:v", "libx265", "-tag:v", "hvc1", "-preset", "fast"])
        .args([
            "-x265-params",
            "log-level=none",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
        ])
        .arg(video_rate.to_string())
        .arg("-maxrate")
        .arg(video_rate.to_string())
        .arg("-bufsize")
        .arg((video_rate * 2).to_string())
        .args(["-c:a", "aac", "-ac", "2", "-ar", "44100", "-b:a"])
        .arg(AUDIO_BITRATE.to_string())
        .args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(&output);
    execute(command, Some(&output), deadline, &mut cancelled)?;
    let encoded = probe(&output, false, Frames::Decoded, deadline, &mut cancelled)?;
    ensure!(
        encoded.codec == "hevc"
            && encoded.width % 16 == 0
            && encoded.height % 16 == 0
            && encoded.width.max(encoded.height) <= u64::from(VIDEO_BOX.1)
            && encoded.width.min(encoded.height) <= u64::from(VIDEO_BOX.0)
            && encoded.frame_rate <= 30.01
            && encoded.audio == original.audio
            && (encoded.duration - original.duration).abs() <= 0.5,
        codes::MEDIA_ENCODER_FAILED
    );
    let mp4 = std::fs::read(&output)?;
    let cover = cover(source, deadline)?;
    Ok(PreparedVideo {
        mp4,
        width: u32::try_from(encoded.width)?,
        height: u32::try_from(encoded.height)?,
        cover,
    })
}

/// The cover: the source's first frame, fitted to 1280×1280 and written as a
/// JPEG with the cover's quality search.
fn cover(source: &Path, deadline: Instant) -> Result<Vec<u8>> {
    let dir = wechat_platform::private_tempdir("wechat-moments-cover-")?;
    let frame = dir.path().join("frame.png");
    let mut command = ffmpeg(source);
    command
        .args(["-map", "0:V:0", "-frames:v", "1", "-an", "-sn", "-dn"])
        .args(["-map_metadata", "-1", "-c:v", "png", "-f", "image2"])
        .arg(&frame);
    execute(command, Some(&frame), deadline, &mut || Ok(()))?;
    let bytes = std::fs::read(&frame)?;
    let image = decode(&bytes, &[ImageFormat::Png])?;
    let size = fit(image.width(), image.height(), COVER_BOX, COVER_BOX);
    let rgb = flatten(&image, size);
    search(&rgb, bytes.len(), &COVER_SEARCH)
}

#[cfg(test)]
#[path = "moments_post_media_tests.rs"]
mod tests;
