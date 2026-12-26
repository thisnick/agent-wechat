//! Photo and video preparation with generated inputs.
use super::*;

fn encoded(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn decoded(jpeg: &[u8]) -> DynamicImage {
    assert_eq!(image::guess_format(jpeg).unwrap(), ImageFormat::Jpeg);
    image::load_from_memory(jpeg).unwrap()
}

/// A noisy picture, so JPEG sizes are realistic.
fn noise(width: u32, height: u32) -> DynamicImage {
    let mut seed = 0x9e37_79b9_u32;
    DynamicImage::ImageRgb8(image::RgbImage::from_fn(width, height, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
    }))
}

#[test]
fn photos_fit_the_official_boxes_without_scaling_up() {
    let landscape = prepare_photo(&encoded(&noise(1600, 1200), ImageFormat::Png)).unwrap();
    assert_eq!((landscape.width, landscape.height), (1440, 1080));
    assert_eq!(decoded(&landscape.jpeg).width(), 1440);
    let portrait = prepare_photo(&encoded(&noise(1000, 2000), ImageFormat::Jpeg)).unwrap();
    assert_eq!((portrait.width, portrait.height), (720, 1440));
    // Smaller than the box: kept as it is.
    let small = prepare_photo(&encoded(&noise(300, 200), ImageFormat::Bmp)).unwrap();
    assert_eq!((small.width, small.height), (300, 200));
    // A long image keeps its longest edge up to 10 800.
    let long = prepare_photo(&encoded(&noise(12_000, 100), ImageFormat::Png)).unwrap();
    assert_eq!((long.width, long.height), (10_800, 90));
    // Re-encoding drops EXIF and other metadata.
    assert!(!landscape.jpeg.windows(4).any(|w| w == b"Exif"));
}

#[test]
fn exif_orientation_is_applied_before_scaling() {
    let mut source = encoded(&noise(400, 200), ImageFormat::Jpeg);
    // APP1 Exif segment whose only entry is Orientation = 6 (rotate 90 degrees).
    let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
    exif.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
    let mut segment = vec![0xff, 0xe1];
    segment.extend(((exif.len() + 2) as u16).to_be_bytes());
    segment.extend(exif);
    source.splice(2..2, segment);
    let photo = prepare_photo(&source).unwrap();
    assert_eq!((photo.width, photo.height), (200, 400));
    assert!(!photo.jpeg.windows(4).any(|w| w == b"Exif"));
}

#[test]
fn transparency_is_flattened_onto_white() {
    let clear = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        64,
        image::Rgba([255, 0, 0, 0]),
    ));
    let photo = prepare_photo(&encoded(&clear, ImageFormat::Png)).unwrap();
    let pixel = decoded(&photo.jpeg).to_rgb8().get_pixel(32, 32).0;
    assert!(pixel.iter().all(|c| *c >= 250), "{pixel:?}");
    // A small picture keeps quality 100.
    assert!(photo.jpeg.len() < 200 * KIB);
}

#[test]
fn other_formats_are_refused() {
    let gif = encoded(&noise(16, 16), ImageFormat::Gif);
    let error = prepare_photo(&gif).err().unwrap();
    assert!(codes::MOMENT_POST_MEDIA_UNSUPPORTED.is(&error));
    let error = prepare_photo(b"not an image").err().unwrap();
    assert!(codes::MOMENT_POST_MEDIA_UNSUPPORTED.is(&error));
}

fn video(seconds: u32, size: &str) -> (wechat_platform::PrivateTempDir, std::path::PathBuf) {
    let dir = wechat_platform::private_tempdir("wechat-moments-video-test-").unwrap();
    let path = dir.path().join("source.mp4");
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i"])
        .arg(format!("testsrc=size={size}:rate=60:duration={seconds}"))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={seconds}"))
        .args([
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    (dir, path)
}

#[test]
fn a_video_is_transcoded_to_hevc_within_the_box_with_a_cover() {
    let (_dir, source) = video(2, "1000x562");
    let prepared = prepare_video(&source).unwrap();
    // 1000×562 fits 1280×720 already; each side is rounded down to 16.
    assert_eq!((prepared.width, prepared.height), (992, 560));
    let dir = wechat_platform::private_tempdir("wechat-moments-video-out-").unwrap();
    let output = dir.path().join("out.mp4");
    std::fs::write(&output, &prepared.mp4).unwrap();
    let probed = probe(
        &output,
        false,
        Frames::Decoded,
        Instant::now() + VIDEO_TIMEOUT,
        &mut || Ok(()),
    )
    .unwrap();
    assert_eq!(probed.codec, "hevc");
    assert!(probed.audio);
    assert!(probed.frame_rate <= 30.01);
    let cover = decoded(&prepared.cover);
    assert_eq!((cover.width(), cover.height()), (1000, 562));
}

#[test]
fn a_portrait_video_fits_720_by_1280() {
    let (_dir, source) = video(2, "1080x1920");
    let prepared = prepare_video(&source).unwrap();
    assert_eq!((prepared.width, prepared.height), (720, 1280));
    let cover = decoded(&prepared.cover);
    assert_eq!((cover.width(), cover.height()), (720, 1280));
}

#[test]
fn videos_must_last_more_than_one_and_at_most_thirty_seconds() {
    for seconds in [1, 31] {
        let (_dir, source) = video(seconds, "160x120");
        let error = prepare_video(&source).err().unwrap();
        assert!(
            codes::MOMENT_POST_VIDEO_DURATION.is(&error),
            "{seconds}: {error:#}"
        );
    }
}

#[test]
fn a_file_that_is_not_a_video_container_is_refused_before_ffprobe() {
    let dir = wechat_platform::private_tempdir("wechat-moments-video-test-").unwrap();
    let path = dir.path().join("clip.mp4");
    std::fs::write(&path, b"plain text, not a video container").unwrap();
    let error = prepare_video(&path).err().unwrap();
    assert!(
        codes::MOMENT_POST_MEDIA_UNSUPPORTED.is_in(&error),
        "{error:#}"
    );
}
