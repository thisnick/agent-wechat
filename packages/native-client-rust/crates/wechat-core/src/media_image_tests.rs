use super::*;
use wechat_protocol::media::PreparedImageUpload;

fn encode_blank(width: u32, height: u32, format: image::ImageFormat) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut bytes, format)
        .unwrap();
    bytes.into_inner()
}

fn encode_blank_luma(width: u32, height: u32, format: image::ImageFormat) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_luma8(width, height)
        .write_to(&mut bytes, format)
        .unwrap();
    bytes.into_inner()
}

fn encode_striped_jpeg(width: u32, height: u32) -> Vec<u8> {
    // Give the JPEG enough structure to exceed the 65,520-byte passthrough threshold
    // while keeping debug-build encoding fast.
    let mut rgb = image::RgbImage::new(width, height);
    let mut noise = 0x9e37_79b9u32;
    for y in (0..height).step_by(64) {
        let band_end = (y + 8).min(height);
        for yy in y..band_end {
            for x in 0..width {
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                let [r, g, b, _] = noise.to_le_bytes();
                rgb.put_pixel(x, yy, image::Rgb([r, g, b]));
            }
        }
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85)
        .encode_image(&rgb)
        .unwrap();
    bytes.into_inner()
}

fn prepared_upload(original: &[u8], standard: &[u8], thumbnail: &[u8]) -> PreparedImageUpload {
    PreparedImageUpload::with_material(
        original,
        standard,
        thumbnail,
        "tall-screenshot.jpg",
        "filehelper",
        &[3; 16],
        "0123456789abcdef0123456789abcdef",
    )
    .unwrap()
}

#[test]
fn tall_jpeg_screenshots_prepare_for_original_and_standard_sends() {
    // 1080x12000 (12.96 MP, full-decode path) and 1080x20000 (21.6 MP, IDCT-scaled path),
    // plus exact-edge 16x32768 and 32768x16 images.
    let tall_12k = encode_striped_jpeg(1080, 12_000);
    assert!(tall_12k.len() > 65_520);
    let tall_20k = encode_striped_jpeg(1080, 20_000);
    assert!(tall_20k.len() > 65_520);
    let decoded_20k = decode_send_image(&tall_20k).unwrap();
    assert_eq!((decoded_20k.width(), decoded_20k.height()), (135, 2500));
    assert!(decoded_20k.as_bytes().len() < 2 * 1024 * 1024);

    for (source, expected) in [
        (tall_12k, (1080u32, 12_000u32)),
        (tall_20k, (1080, 20_000)),
        (
            encode_blank(16, 32_768, image::ImageFormat::Jpeg),
            (16, 32_768),
        ),
        (
            encode_blank(32_768, 16, image::ImageFormat::Jpeg),
            (32_768, 16),
        ),
    ] {
        let (original, standard, thumbnail) = image_variants(
            &source,
            None,
            None,
            ImageVariantSizing::DownscaleOnly,
            ImageSendQuality::Original,
        )
        .unwrap()
        .parts();
        assert_eq!(original, source);
        let upload = prepared_upload(&original, &standard, &thumbnail);
        assert_eq!((upload.width, upload.height), expected);
        assert!(upload.standard.width >= 1 && upload.standard.height >= 1);
        assert!(upload.standard.width <= 640 && upload.standard.height <= 640);
        assert!(upload.thumbnail.width >= 1 && upload.thumbnail.height >= 1);
        assert!(upload.thumbnail.width <= 160 && upload.thumbnail.height <= 160);
        assert!(standard.len() <= 65_520 && thumbnail.len() <= 65_520);

        let (std_original, std_standard, std_thumbnail) = image_variants(
            &source,
            None,
            None,
            ImageVariantSizing::DownscaleOnly,
            ImageSendQuality::Standard,
        )
        .unwrap()
        .parts();
        let std_upload = prepared_upload(&std_original, &std_standard, &std_thumbnail);
        assert!(std_upload.standard.width <= 640 && std_upload.standard.height <= 640);
        assert!(std_upload.thumbnail.width <= 160 && std_upload.thumbnail.height <= 160);
        assert!(std_original.len() <= 65_520);
        assert!(std_standard.len() <= 65_520 && std_thumbnail.len() <= 65_520);
    }
}

#[test]
fn small_byte_tall_jpeg_in_standard_mode_and_supplied_standard_stays_bounded() {
    // 16x32768 JPEG is at MAX_SEND_IMAGE_EDGE yet compresses well under 65,520 bytes.
    let small_tall = encode_blank(16, 32_768, image::ImageFormat::Jpeg);
    assert!(small_tall.len() <= 65_520);

    let (original, standard, thumbnail) = image_variants(
        &small_tall,
        None,
        None,
        ImageVariantSizing::DownscaleOnly,
        ImageSendQuality::Standard,
    )
    .unwrap()
    .parts();
    assert_eq!(original, small_tall);
    let upload = prepared_upload(&original, &standard, &thumbnail);
    assert_eq!((upload.width, upload.height), (16, 32_768));
    assert_eq!((upload.standard.width, upload.standard.height), (1, 640));
    assert_eq!((upload.thumbnail.width, upload.thumbnail.height), (1, 160));

    // A caller-supplied tall standard JPEG also decodes through `decode_send_image`
    // when deriving a thumbnail rather than an unbounded `image::load_from_memory`.
    let (_, _, derived_thumb) = image_variants(
        &small_tall,
        Some(small_tall.clone()),
        None,
        ImageVariantSizing::DownscaleOnly,
        ImageSendQuality::Standard,
    )
    .unwrap()
    .parts();
    let inspected_thumb = wechat_protocol::media::inspect_image(&derived_thumb).unwrap();
    assert_eq!((inspected_thumb.width, inspected_thumb.height), (1, 160));
    assert!(derived_thumb.len() <= 65_520);
}

#[test]
fn tall_png_screenshots_prepare_for_original_and_standard_sends() {
    for (width, height) in [(1080u32, 5_000u32), (1080, 12_000), (16, 32_768)] {
        let source = encode_blank(width, height, image::ImageFormat::Png);
        let (original, standard, thumbnail) = image_variants(
            &source,
            None,
            None,
            ImageVariantSizing::DownscaleOnly,
            ImageSendQuality::Original,
        )
        .unwrap()
        .parts();
        assert_eq!(
            image::guess_format(&original).unwrap(),
            image::ImageFormat::Jpeg
        );
        let upload = prepared_upload(&original, &standard, &thumbnail);
        assert_eq!((upload.width, upload.height), (width, height));
        assert!(upload.standard.width <= 640 && upload.standard.height <= 640);
        assert!(upload.thumbnail.width <= 160 && upload.thumbnail.height <= 160);

        let (std_original, std_standard, std_thumbnail) = image_variants(
            &source,
            None,
            None,
            ImageVariantSizing::DownscaleOnly,
            ImageSendQuality::Standard,
        )
        .unwrap()
        .parts();
        let std_upload = prepared_upload(&std_original, &std_standard, &std_thumbnail);
        assert!(std_upload.width <= 1280 && std_upload.height <= 1280);
        assert!(std_upload.standard.width <= 640 && std_upload.standard.height <= 640);
        assert!(std_upload.thumbnail.width <= 160 && std_upload.thumbnail.height <= 160);
    }
}

#[test]
fn send_image_decode_still_rejects_above_max_edge_and_pixel_budgets() {
    for (width, height) in [(32_769, 16), (16, 32_769)] {
        for format in [image::ImageFormat::Jpeg, image::ImageFormat::Png] {
            let source = encode_blank(width, height, format);
            let error = decode_send_image(&source).unwrap_err();
            assert!(
                codes::IMAGE_DECODE_LIMIT.is(&error),
                "{format:?} {width}x{height} got unexpected error: {error}"
            );
        }
    }
    let over_jpeg_pixels = encode_blank_luma(32_768, 2_000, image::ImageFormat::Jpeg);
    assert!(codes::IMAGE_DECODE_LIMIT.is(&decode_send_image(&over_jpeg_pixels).unwrap_err()));

    let over_png_pixels = encode_blank_luma(1080, 16_000, image::ImageFormat::Png);
    assert!(codes::IMAGE_DECODE_LIMIT.is(&decode_send_image(&over_png_pixels).unwrap_err()));
}
