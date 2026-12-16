//! Preparing profile avatars and Moments cover photos as clean, metadata-free
//! images within WeChat's dimension and byte limits.
use anyhow::{ensure, Context, Result};
use image::{
    codecs::jpeg::JpegEncoder, imageops::FilterType, metadata::Orientation, DynamicImage,
    ImageDecoder, Rgb, RgbImage,
};
use std::io::Cursor;

/// Maximum accepted raw input bytes for an avatar or Moments cover upload (10 MiB).
pub const MAX_PROFILE_IMAGE_INPUT_BYTES: usize = 10 * 1024 * 1024;
/// Longest prepared avatar edge. Local policy based on successful 2560 px uploads.
pub const MAX_AVATAR_EDGE: u32 = 2560;
/// Maximum width or height in pixels for a prepared Moments cover image.
pub const MAX_COVER_EDGE: u32 = 1440;
/// Maximum width or height in pixels for the companion Moments cover preview
/// image (`media[0]`, whose URL WeChat stores as `SnsBGImgID`).
pub const MAX_COVER_THUMB_EDGE: u32 = 1080;
/// Soft byte budget for an encoded profile JPEG before stepping down quality.
const TARGET_JPEG_BYTES: usize = 2 * 1024 * 1024;
/// Primary JPEG encoding quality for avatars and full covers.
const PRIMARY_JPEG_QUALITY: u8 = 88;
/// Fallback JPEG encoding quality if primary output exceeds [`TARGET_JPEG_BYTES`].
const FALLBACK_JPEG_QUALITY: u8 = 78;
/// JPEG encoding quality for the Moments cover preview entry.
const THUMB_JPEG_QUALITY: u8 = 85;

/// One prepared, metadata-free image ready for WeChat upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedProfileImage {
    /// JPEG or PNG bytes without source metadata.
    pub bytes: Vec<u8>,
    /// Output width in pixels.
    pub width: u32,
    /// Output height in pixels.
    pub height: u32,
}

/// Prepared thumbnail/preview and full images for a Moments cover upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedMomentsCover {
    /// Preview/banner image sent as `media[0]` (referenced by `SnsBGImgID`).
    pub thumb: PreparedProfileImage,
    /// Full-resolution cover image sent as `media[1]`.
    pub cover: PreparedProfileImage,
}

fn decode_checked_image(source: &[u8]) -> Result<DynamicImage> {
    ensure!(
        !source.is_empty() && source.len() <= MAX_PROFILE_IMAGE_INPUT_BYTES,
        "image_size_limit"
    );
    let inspection = crate::inspect_image(source)?;
    ensure!(
        matches!(
            inspection.content_type.as_str(),
            "image/jpeg" | "image/png" | "image/webp" | "image/gif"
        ),
        "image_format_unsupported"
    );
    ensure!(
        inspection.width > 0 && inspection.height > 0,
        "image_decode_failed"
    );
    let mut reader = image::ImageReader::new(Cursor::new(source))
        .with_guessed_format()
        .map_err(|_| anyhow::anyhow!("image_format_unsupported"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(32_768);
    limits.max_image_height = Some(32_768);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| anyhow::anyhow!("image_decode_failed"))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img =
        DynamicImage::from_decoder(decoder).map_err(|_| anyhow::anyhow!("image_decode_failed"))?;
    img.apply_orientation(orientation);
    Ok(img)
}

/// Flatten any alpha channel onto a white background so transparent PNG/WebP
/// inputs produce predictable opaque JPEGs instead of black silhouettes.
fn flatten_to_rgb(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    RgbImage::from_fn(w, h, |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let alpha = u16::from(a);
        let inv = 255 - alpha;
        let blend = |c: u8| -> u8 { ((u16::from(c) * alpha + 255 * inv + 127) / 255) as u8 };
        Rgb([blend(r), blend(g), blend(b)])
    })
}

fn fit_and_encode_jpeg(
    img: &DynamicImage,
    max_edge: u32,
    quality: u8,
) -> Result<PreparedProfileImage> {
    let resized = if img.width() > max_edge || img.height() > max_edge {
        img.resize(max_edge, max_edge, FilterType::Lanczos3)
    } else {
        img.clone()
    };
    let rgb = flatten_to_rgb(&resized);
    let (width, height) = rgb.dimensions();
    let mut bytes = encode_rgb_jpeg(&rgb, quality)?;
    if bytes.len() > TARGET_JPEG_BYTES && quality > FALLBACK_JPEG_QUALITY {
        bytes = encode_rgb_jpeg(&rgb, FALLBACK_JPEG_QUALITY)?;
    }
    Ok(PreparedProfileImage {
        bytes,
        width,
        height,
    })
}

fn encode_rgb_jpeg(rgb: &RgbImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder.encode_image(rgb).context("image_decode_failed")?;
    Ok(out)
}

// After full decoding, retain only structural chunks of opaque RGB PNGs.
// Orientation, transparency and animation require rendering the decoded frame.
fn clean_rgb_png(source: &[u8]) -> Option<Vec<u8>> {
    if source.get(25) != Some(&2) {
        return None;
    }
    let mut rest = &source[8..];
    let mut out = source[..8].to_vec();
    while rest.len() >= 12 {
        let size = (u32::from_be_bytes(rest[..4].try_into().ok()?) as usize).checked_add(12)?;
        let (chunk, tail) = rest.split_at_checked(size)?;
        match &chunk[4..8] {
            b"IHDR" | b"IDAT" => out.extend_from_slice(chunk),
            b"IEND" => {
                out.extend_from_slice(chunk);
                return Some(out);
            }
            b"eXIf" | b"tRNS" | b"acTL" | b"fcTL" | b"fdAT" => return None,
            _ => {}
        }
        rest = tail;
    }
    None
}

/// Strip metadata and fit an avatar within MAX_AVATAR_EDGE. Keep PNG when
/// possible. Other inputs and PNGs over the output budget use JPEG.
pub fn prepare_avatar_image(source: &[u8]) -> Result<PreparedProfileImage> {
    let img = decode_checked_image(source)?;
    if source.starts_with(b"\x89PNG\r\n\x1a\n") {
        let resize = img.width().max(img.height()) > MAX_AVATAR_EDGE;
        if !resize {
            if let Some(bytes) = clean_rgb_png(source) {
                return Ok(PreparedProfileImage {
                    bytes,
                    width: img.width(),
                    height: img.height(),
                });
            }
        }
        let scaled;
        let view = if resize {
            scaled = img.resize(MAX_AVATAR_EDGE, MAX_AVATAR_EDGE, FilterType::Lanczos3);
            &scaled
        } else {
            &img
        };
        let mut buf = Cursor::new(Vec::new());
        flatten_to_rgb(view)
            .write_to(&mut buf, image::ImageFormat::Png)
            .context("image_encode_failed")?;
        let bytes = buf.into_inner();
        if bytes.len() <= MAX_PROFILE_IMAGE_INPUT_BYTES {
            return Ok(PreparedProfileImage {
                bytes,
                width: view.width(),
                height: view.height(),
            });
        }
    }
    fit_and_encode_jpeg(&img, MAX_AVATAR_EDGE, PRIMARY_JPEG_QUALITY)
}

/// Validate, strip EXIF/metadata, and encode the preview (`thumb`) and full
/// (`cover`) JPEGs for a Moments cover photo.
pub fn prepare_moments_cover_image(source: &[u8]) -> Result<PreparedMomentsCover> {
    let img = decode_checked_image(source)?;
    let cover = fit_and_encode_jpeg(&img, MAX_COVER_EDGE, PRIMARY_JPEG_QUALITY)?;
    let thumb = fit_and_encode_jpeg(&img, MAX_COVER_THUMB_EDGE, THUMB_JPEG_QUALITY)?;
    Ok(PreparedMomentsCover { thumb, cover })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};

    fn make_png(w: u32, h: u32, alpha: u8) -> Vec<u8> {
        let img = RgbaImage::from_fn(w, h, |x, y| {
            Rgba([(x & 0xff) as u8, (y & 0xff) as u8, 128, alpha])
        });
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn avatar_preparation_flattens_transparency_and_keeps_png() {
        let transparent = make_png(16, 16, 0);
        let prepared = prepare_avatar_image(&transparent).unwrap();
        assert_eq!((prepared.width, prepared.height), (16, 16));
        assert!(prepared.bytes.starts_with(b"\x89PNG"));
        let decoded = image::load_from_memory(&prepared.bytes).unwrap().to_rgb8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 255, 255]);

        let original = make_png(2000, 1000, 255);
        let unchanged = prepare_avatar_image(&original).unwrap();
        assert_eq!((unchanged.width, unchanged.height), (2000, 1000));
        let oversized = make_png(3000, 1500, 255);
        let scaled = prepare_avatar_image(&oversized).unwrap();
        assert_eq!((scaled.width, scaled.height), (2560, 1280));
    }

    #[test]
    fn avatar_rgb_png_preserves_idat_and_strips_ancillary_data() {
        let mut buf = Cursor::new(Vec::new());
        RgbImage::new(16, 16)
            .write_to(&mut buf, ImageFormat::Png)
            .unwrap();
        let mut png = buf.into_inner();
        let plain = prepare_avatar_image(&png).unwrap();
        // Hand-built PNG tEXt chunk containing "key\0private" and its CRC.
        png.splice(33..33,*b"\x00\x00\x00\x0b\x74\x45\x58\x74\x6b\x65\x79\x00\x70\x72\x69\x76\x61\x74\x65\xbd\x7d\xce\x4a");
        let clean = prepare_avatar_image(&png).unwrap();
        assert_eq!(plain.bytes, clean.bytes);
        assert!(!clean.bytes.windows(7).any(|s| s == b"private"));
        assert_eq!(image::load_from_memory(&clean.bytes).unwrap().width(), 16);
    }

    #[test]
    fn moments_cover_preparation_produces_thumb_and_full_jpegs() {
        let png = make_png(1600, 1200, 255);
        let prepared = prepare_moments_cover_image(&png).unwrap();
        assert_eq!((prepared.cover.width, prepared.cover.height), (1440, 1080));
        assert_eq!((prepared.thumb.width, prepared.thumb.height), (1080, 810));
        assert!(prepared.cover.bytes.starts_with(&[0xff, 0xd8, 0xff]));
        assert!(prepared.thumb.bytes.starts_with(&[0xff, 0xd8, 0xff]));
    }

    #[test]
    fn exif_orientation_is_applied_before_stripping_metadata() {
        let base = RgbImage::from_fn(8, 4, |x, y| Rgb([(x * 20) as u8, (y * 40) as u8, 128]));
        let plain_jpeg = encode_rgb_jpeg(&base, 90).unwrap();
        // Minimal APP1 Exif segment setting Orientation = 6 (90 deg CW).
        let exif_app1: &[u8] = &[
            0xff, 0xe1, 0x00, 0x22, b'E', b'x', b'i', b'f', 0x00, 0x00, b'M', b'M', 0x00, 0x2a,
            0x00, 0x00, 0x00, 0x08, 0x00, 0x01, 0x01, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01,
            0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let mut with_exif = Vec::with_capacity(plain_jpeg.len() + exif_app1.len());
        with_exif.extend_from_slice(&plain_jpeg[..2]);
        with_exif.extend_from_slice(exif_app1);
        with_exif.extend_from_slice(&plain_jpeg[2..]);

        let prepared = prepare_avatar_image(&with_exif).unwrap();
        assert_eq!((prepared.width, prepared.height), (4, 8));
        // Output must be clean JPEG without APP1 Exif marker.
        assert!(!prepared.bytes.windows(6).any(|w| w == b"Exif\0\0"));
    }

    #[test]
    fn invalid_or_empty_images_are_rejected_with_declared_codes() {
        assert_eq!(
            prepare_avatar_image(&[]).unwrap_err().to_string(),
            "image_size_limit"
        );
        assert!(prepare_avatar_image(b"not an image").is_err());
    }
}
