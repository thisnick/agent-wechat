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
/// Maximum width or height in pixels for the legacy JPEG avatar fallback
/// (`1440 px`), matching the official client ceiling when the server rejects a
/// higher-resolution or PNG avatar upload.
pub const MAX_LEGACY_AVATAR_EDGE: u32 = 1440;
/// Maximum width or height in pixels for a prepared contact remark image. This
/// is our own choice, the same as for the images above; WeChat's limit is not
/// known.
pub const MAX_CONTACT_REMARK_IMAGE_EDGE: u32 = 1440;
/// Maximum width or height in pixels for a prepared Moments cover image.
pub const MAX_COVER_EDGE: u32 = 1440;
/// Maximum width or height in pixels for the companion Moments cover preview
/// image (`media[0]`, whose URL WeChat stores as `SnsBGImgID`).
pub const MAX_COVER_THUMB_EDGE: u32 = 1080;
/// Soft byte budget for an encoded profile JPEG before stepping down quality.
const TARGET_JPEG_BYTES: usize = 2 * 1024 * 1024;
/// Maximum byte budget for keeping a prepared profile avatar in PNG format;
/// matches the 10 MiB avatar upload limit, falling back to JPEG if PNG output
/// exceeds it.
const MAX_AVATAR_PNG_BYTES: usize = MAX_PROFILE_IMAGE_INPUT_BYTES;
/// Primary JPEG encoding quality for avatars and full covers.
const PRIMARY_JPEG_QUALITY: u8 = 88;
/// Fallback JPEG encoding quality if primary output exceeds [`TARGET_JPEG_BYTES`].
const FALLBACK_JPEG_QUALITY: u8 = 78;
/// Additional JPEG quality steps used if a high-entropy 2560 px image still
/// exceeds [`MAX_PROFILE_IMAGE_INPUT_BYTES`] at [`FALLBACK_JPEG_QUALITY`].
const EMERGENCY_JPEG_QUALITIES: &[u8] = &[68, 55, 42, 30];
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

fn encode_fitted_jpeg(rgb: &RgbImage, quality: u8) -> Result<PreparedProfileImage> {
    encode_fitted_jpeg_within(rgb, quality, MAX_PROFILE_IMAGE_INPUT_BYTES)
}

fn encode_fitted_jpeg_within(
    rgb: &RgbImage,
    quality: u8,
    hard_max_bytes: usize,
) -> Result<PreparedProfileImage> {
    let (mut width, mut height) = rgb.dimensions();
    let mut bytes = encode_rgb_jpeg(rgb, quality)?;
    if bytes.len() > TARGET_JPEG_BYTES && quality > FALLBACK_JPEG_QUALITY {
        bytes = encode_rgb_jpeg(rgb, FALLBACK_JPEG_QUALITY)?;
    }
    if bytes.len() > hard_max_bytes {
        for &step_quality in EMERGENCY_JPEG_QUALITIES {
            if step_quality >= quality {
                continue;
            }
            bytes = encode_rgb_jpeg(rgb, step_quality)?;
            if bytes.len() <= hard_max_bytes {
                break;
            }
        }
    }
    if bytes.len() > hard_max_bytes && width.max(height) > MAX_COVER_EDGE {
        let shrunk = DynamicImage::ImageRgb8(rgb.clone())
            .resize(MAX_COVER_EDGE, MAX_COVER_EDGE, FilterType::Lanczos3)
            .to_rgb8();
        (width, height) = shrunk.dimensions();
        bytes = encode_rgb_jpeg(&shrunk, FALLBACK_JPEG_QUALITY)?;
        for &step_quality in EMERGENCY_JPEG_QUALITIES {
            if bytes.len() <= hard_max_bytes {
                break;
            }
            bytes = encode_rgb_jpeg(&shrunk, step_quality)?;
        }
    }
    ensure!(bytes.len() <= hard_max_bytes, "image_size_limit");
    Ok(PreparedProfileImage {
        bytes,
        width,
        height,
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
    encode_fitted_jpeg(&rgb, quality)
}

fn encode_rgb_jpeg(rgb: &RgbImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder.encode_image(rgb).context("image_decode_failed")?;
    Ok(out)
}

// After full decoding, retain only structural chunks of standard 8-bit opaque RGB PNGs.
// Orientation, transparency, animation, 16-bit depth, unknown critical chunks, split
// IDAT runs, or trailing bytes require re-rendering the decoded frame. As in
// `sticker_png::classify`, bytes inside a contiguous IDAT run after the compressed
// stream ends are not re-inflated here.
fn clean_rgb_png(source: &[u8]) -> Option<Vec<u8>> {
    let mut rest = source.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let mut out = source[..8].to_vec();
    let (mut saw_ihdr, mut saw_idat, mut idat_ended) = (false, false, false);
    while rest.len() >= 12 {
        let length = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        let size = length.checked_add(12)?;
        let (chunk, tail) = rest.split_at_checked(size)?;
        let kind = &chunk[4..8];
        match (kind, length) {
            (b"IHDR", 13) if !saw_ihdr => {
                // Require 8-bit truecolor RGB (bit_depth = 8, color_type = 2).
                if chunk.get(16..18) != Some(&[8, 2]) {
                    return None;
                }
                saw_ihdr = true;
                out.extend_from_slice(chunk);
            }
            (b"IDAT", _) if saw_ihdr && !idat_ended => {
                saw_idat = true;
                out.extend_from_slice(chunk);
            }
            (b"IEND", 0) if saw_idat && tail.is_empty() => {
                out.extend_from_slice(chunk);
                return Some(out);
            }
            (b"eXIf" | b"tRNS" | b"acTL" | b"fcTL" | b"fdAT", _) => return None,
            // Only drop ancillary chunks (lowercase first byte); unknown critical
            // chunks or misplaced structural chunks fall back to re-encoding.
            _ if kind[0].is_ascii_lowercase() => {
                idat_ended |= saw_idat;
            }
            _ => return None,
        }
        rest = tail;
    }
    None
}

/// Strip metadata and fit an avatar within MAX_AVATAR_EDGE. Keep PNG within
/// the 10 MiB upload budget when possible; other inputs and oversized PNG
/// outputs fall back to JPEG.
pub fn prepare_avatar_image(source: &[u8]) -> Result<PreparedProfileImage> {
    prepare_avatar_image_with_png_budget(source, MAX_AVATAR_PNG_BYTES)
}

fn prepare_avatar_image_with_png_budget(
    source: &[u8],
    max_png_bytes: usize,
) -> Result<PreparedProfileImage> {
    let img = decode_checked_image(source)?;
    if source.starts_with(b"\x89PNG\r\n\x1a\n") {
        let resize = img.width().max(img.height()) > MAX_AVATAR_EDGE;
        if !resize {
            if let Some(bytes) = clean_rgb_png(source) {
                if bytes.len() <= max_png_bytes {
                    return Ok(PreparedProfileImage {
                        bytes,
                        width: img.width(),
                        height: img.height(),
                    });
                }
                return encode_fitted_jpeg(&flatten_to_rgb(&img), PRIMARY_JPEG_QUALITY);
            }
        }
        let scaled;
        let view = if resize {
            scaled = img.resize(MAX_AVATAR_EDGE, MAX_AVATAR_EDGE, FilterType::Lanczos3);
            &scaled
        } else {
            &img
        };
        let rgb = flatten_to_rgb(view);
        let mut buf = Cursor::new(Vec::new());
        rgb.write_to(&mut buf, image::ImageFormat::Png)
            .context("image_decode_failed")?;
        let bytes = buf.into_inner();
        if bytes.len() <= max_png_bytes {
            return Ok(PreparedProfileImage {
                bytes,
                width: rgb.width(),
                height: rgb.height(),
            });
        }
        return encode_fitted_jpeg(&rgb, PRIMARY_JPEG_QUALITY);
    }
    fit_and_encode_jpeg(&img, MAX_AVATAR_EDGE, PRIMARY_JPEG_QUALITY)
}

/// Validate, strip metadata, and encode an avatar as a legacy JPEG fitted
/// within [`MAX_LEGACY_AVATAR_EDGE`] (`1440 px`). Used as a fallback when
/// WeChat rejects a higher-resolution or PNG avatar upload with `ret = -2`.
pub fn prepare_legacy_avatar_jpeg(source: &[u8]) -> Result<PreparedProfileImage> {
    let img = decode_checked_image(source)?;
    fit_and_encode_jpeg(&img, MAX_LEGACY_AVATAR_EDGE, PRIMARY_JPEG_QUALITY)
}

/// Validate a private contact remark image, strip its metadata and encode it
/// as a JPEG at most [`MAX_CONTACT_REMARK_IMAGE_EDGE`] on its longest side.
pub fn prepare_contact_remark_image(source: &[u8]) -> Result<PreparedProfileImage> {
    let img = decode_checked_image(source)?;
    fit_and_encode_jpeg(&img, MAX_CONTACT_REMARK_IMAGE_EDGE, PRIMARY_JPEG_QUALITY)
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
        // Constructed directly from the W3C PNG (RFC 2083) and zlib/deflate (RFC 1950/1951)
        // specifications rather than `image`'s encoder: a 1x1 8-bit RGB red pixel with
        // ancillary `tEXt` ("Author\0private") and `gAMA` (0.45455) chunks.
        const SPEC_PNG_WITH_ANCILLARY: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 2, 0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 14, 116, 69, 88, 116, 65, 117, 116, 104,
            111, 114, 0, 112, 114, 105, 118, 97, 116, 101, 60, 188, 83, 120, 0, 0, 0, 4, 103, 65,
            77, 65, 0, 0, 177, 143, 11, 252, 97, 5, 0, 0, 0, 15, 73, 68, 65, 84, 120, 1, 1, 4, 0,
            251, 255, 0, 255, 0, 0, 3, 1, 1, 0, 141, 29, 229, 130, 0, 0, 0, 0, 73, 69, 78, 68, 174,
            66, 96, 130,
        ];
        const EXPECTED_CLEAN_PNG: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 2, 0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 15, 73, 68, 65, 84, 120, 1, 1, 4, 0, 251,
            255, 0, 255, 0, 0, 3, 1, 1, 0, 141, 29, 229, 130, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
            96, 130,
        ];

        let clean = prepare_avatar_image(SPEC_PNG_WITH_ANCILLARY).unwrap();
        assert_eq!(clean.bytes, EXPECTED_CLEAN_PNG);
        assert_eq!((clean.width, clean.height), (1, 1));
        assert!(!clean.bytes.windows(7).any(|s| s == b"private"));
        assert!(!clean.bytes.windows(4).any(|s| s == b"gAMA"));
        let decoded = image::load_from_memory(&clean.bytes).unwrap().to_rgb8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0]);
    }

    #[test]
    fn clean_rgb_png_reencodes_exif_trns_apng_16bit_and_split_idat() {
        let mut base_buf = Cursor::new(Vec::new());
        RgbImage::from_fn(8, 4, |x, y| {
            if x == 0 && y == 0 {
                Rgb([0, 0, 0])
            } else {
                Rgb([40, 80, 120])
            }
        })
        .write_to(&mut base_buf, ImageFormat::Png)
        .unwrap();
        let base_png = base_buf.into_inner();

        // 1. eXIf chunk (Orientation = 6, 90 deg CW): must re-render rotated to (4, 8).
        const EXIF_ORIENTATION_6: &[u8] = &[
            0, 0, 0, 26, 101, 88, 73, 102, 77, 77, 0, 42, 0, 0, 0, 8, 0, 1, 1, 18, 0, 3, 0, 0, 0,
            1, 0, 6, 0, 0, 0, 0, 0, 0, 214, 103, 75, 105,
        ];
        let mut with_exif = base_png.clone();
        with_exif.splice(33..33, EXIF_ORIENTATION_6.iter().copied());
        assert!(clean_rgb_png(&with_exif).is_none());
        let rotated = prepare_avatar_image(&with_exif).unwrap();
        assert!(rotated.bytes.starts_with(b"\x89PNG"));
        assert_eq!((rotated.width, rotated.height), (4, 8));
        assert!(!rotated.bytes.windows(4).any(|s| s == b"eXIf"));

        // 2. tRNS chunk marking RGB (0, 0, 0) transparent: must re-render onto white matte.
        const TRNS_BLACK: &[u8] = &[
            0, 0, 0, 6, 116, 82, 78, 83, 0, 0, 0, 0, 0, 0, 110, 166, 7, 145,
        ];
        let mut with_trns = base_png.clone();
        with_trns.splice(33..33, TRNS_BLACK.iter().copied());
        assert!(clean_rgb_png(&with_trns).is_none());
        let matted = prepare_avatar_image(&with_trns).unwrap();
        assert!(matted.bytes.starts_with(b"\x89PNG"));
        assert!(!matted.bytes.windows(4).any(|s| s == b"tRNS"));
        let decoded = image::load_from_memory(&matted.bytes).unwrap().to_rgb8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [40, 80, 120]);

        // 3. APNG chunks (acTL + fcTL): must not pass through verbatim.
        let mut apng = Vec::new();
        RgbImage::new(1, 1)
            .write_to(&mut Cursor::new(&mut apng), ImageFormat::Png)
            .unwrap();
        apng.splice(
            33..33,
            [
                0, 0, 0, 8, 97, 99, 84, 76, 0, 0, 0, 1, 0, 0, 0, 0, 180, 45, 233, 160, 0, 0, 0, 26,
                102, 99, 84, 76, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
                0, 10, 0, 0, 90, 127, 48, 208,
            ],
        );
        assert!(clean_rgb_png(&apng).is_none());
        let static_png = prepare_avatar_image(&apng).unwrap();
        assert!(static_png.bytes.starts_with(b"\x89PNG"));
        assert!(!static_png.bytes.windows(4).any(|s| s == b"acTL"));

        // 4. 16-bit RGB PNG: must normalize to 8-bit rather than passing through.
        let mut rgb16_buf = Cursor::new(Vec::new());
        let rgb16 = image::ImageBuffer::from_pixel(4, 4, Rgb([1000u16, 2000, 3000]));
        DynamicImage::ImageRgb16(rgb16)
            .write_to(&mut rgb16_buf, ImageFormat::Png)
            .unwrap();
        let rgb16_png = rgb16_buf.into_inner();
        assert_eq!(rgb16_png.get(24..26), Some(&[16, 2][..]));
        assert!(clean_rgb_png(&rgb16_png).is_none());
        let norm = prepare_avatar_image(&rgb16_png).unwrap();
        assert!(norm.bytes.starts_with(b"\x89PNG"));
        assert_eq!(norm.bytes.get(24..26), Some(&[8, 2][..]));

        // 5. Split IDAT run separated by ancillary chunk: must re-render cleanly.
        let end = base_png.len() - 12;
        let split_idat = [
            &base_png[..end],
            b"\x00\x00\x00\x0etEXtAuthor\x00private\x3c\xbcSx",
            b"\x00\x00\x00\x06IDAThidden\x09iQ\xde",
            &base_png[end..],
        ]
        .concat();
        assert!(clean_rgb_png(&split_idat).is_none());
        let reencoded = prepare_avatar_image(&split_idat).unwrap();
        assert!(reencoded.bytes.starts_with(b"\x89PNG"));
        assert!(!reencoded.bytes.windows(6).any(|s| s == b"hidden"));
    }

    #[test]
    fn avatar_png_over_10mib_reencode_falls_back_to_jpeg() {
        // An 8-bit grayscale noise PNG at 2560x2560 is ~6.6 MiB (valid <= 10 MiB input),
        // but expands to a 3-channel RGB PNG > 10 MiB when re-rendered, exercising the
        // real 10 MiB PNG output cap -> JPEG fallback in `prepare_avatar_image`.
        let mut seed = 0x1234_5678u32;
        let luma = image::GrayImage::from_fn(2560, 2560, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            image::Luma([(seed & 0xff) as u8])
        });
        let mut luma_buf = Cursor::new(Vec::new());
        DynamicImage::ImageLuma8(luma)
            .write_to(&mut luma_buf, ImageFormat::Png)
            .unwrap();
        let gray_png = luma_buf.into_inner();
        assert!(gray_png.len() <= MAX_PROFILE_IMAGE_INPUT_BYTES);
        assert!(clean_rgb_png(&gray_png).is_none());

        let prepared = prepare_avatar_image(&gray_png).unwrap();
        assert!(prepared.bytes.starts_with(&[0xff, 0xd8, 0xff]));
        assert_eq!((prepared.width, prepared.height), (2560, 2560));
        assert!(prepared.bytes.len() <= MAX_PROFILE_IMAGE_INPUT_BYTES);
    }

    #[test]
    fn high_entropy_2560px_color_avatar_stays_within_10mib_upload_limit() {
        let mut seed = 0x51a7_9b2du32;
        let rgb = RgbImage::from_fn(2560, 2560, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let b = seed.to_le_bytes();
            Rgb([b[0], b[1], b[2]])
        });
        let fitted = encode_fitted_jpeg(&rgb, PRIMARY_JPEG_QUALITY).unwrap();
        assert!(fitted.bytes.starts_with(&[0xff, 0xd8, 0xff]));
        assert!(
            fitted.bytes.len() <= MAX_PROFILE_IMAGE_INPUT_BYTES,
            "fitted avatar {} bytes exceeded 10 MiB upload limit",
            fitted.bytes.len()
        );
        let inspected = crate::inspect_image(&fitted.bytes).unwrap();
        assert_eq!(inspected.content_type, "image/jpeg");
        assert_eq!(
            (inspected.width, inspected.height),
            (fitted.width, fitted.height)
        );

        // Passing a valid <= 10 MiB high-entropy JPEG back through `prepare_avatar_image`
        // must also stay within the 10 MiB upload limit.
        let prepared = prepare_avatar_image(&fitted.bytes).unwrap();
        assert!(prepared.bytes.starts_with(&[0xff, 0xd8, 0xff]));
        assert!(prepared.bytes.len() <= MAX_PROFILE_IMAGE_INPUT_BYTES);

        // Verify the emergency quality step-down and hard ceiling enforcement directly.
        let small = RgbImage::from_fn(256, 256, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let b = seed.to_le_bytes();
            Rgb([b[0], b[1], b[2]])
        });
        let q78_len = encode_rgb_jpeg(&small, FALLBACK_JPEG_QUALITY)
            .unwrap()
            .len();
        let stepped = encode_fitted_jpeg_within(&small, PRIMARY_JPEG_QUALITY, q78_len - 1).unwrap();
        assert!(stepped.bytes.starts_with(&[0xff, 0xd8, 0xff]));
        assert!(stepped.bytes.len() < q78_len);
        assert_eq!(
            encode_fitted_jpeg_within(&small, PRIMARY_JPEG_QUALITY, 16)
                .unwrap_err()
                .to_string(),
            "image_size_limit"
        );
    }

    #[test]
    fn avatar_png_over_budget_falls_back_to_jpeg_on_both_fast_and_reencode_paths() {
        let mut seed = 0x8765_4321u32;
        let mut next_rgb = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let b = seed.to_le_bytes();
            [b[0], b[1], b[2]]
        };

        // Fast path: opaque 8-bit RGB PNG over the PNG budget (`clean_rgb_png` returns Some).
        let rgb_noise = RgbImage::from_fn(128, 128, |_, _| Rgb(next_rgb()));
        let mut rgb_buf = Cursor::new(Vec::new());
        rgb_noise.write_to(&mut rgb_buf, ImageFormat::Png).unwrap();
        let rgb_png = rgb_buf.into_inner();
        let cleaned = clean_rgb_png(&rgb_png).expect("8-bit RGB PNG uses fast path");
        let kept = prepare_avatar_image_with_png_budget(&rgb_png, cleaned.len()).unwrap();
        assert!(kept.bytes.starts_with(b"\x89PNG"));
        let fast_fallback =
            prepare_avatar_image_with_png_budget(&rgb_png, cleaned.len() - 1).unwrap();
        assert!(fast_fallback.bytes.starts_with(&[0xff, 0xd8, 0xff]));
        assert_eq!((fast_fallback.width, fast_fallback.height), (128, 128));

        // Re-encode path: RGBA PNG over the PNG budget (`clean_rgb_png` returns None).
        let rgba_noise = RgbaImage::from_fn(128, 128, |_, _| {
            let [r, g, b] = next_rgb();
            Rgba([r, g, b, 255])
        });
        let mut rgba_buf = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(rgba_noise)
            .write_to(&mut rgba_buf, ImageFormat::Png)
            .unwrap();
        let rgba_png = rgba_buf.into_inner();
        assert!(clean_rgb_png(&rgba_png).is_none());
        let reencoded = prepare_avatar_image(&rgba_png).unwrap();
        assert!(reencoded.bytes.starts_with(b"\x89PNG"));
        let reencode_fallback =
            prepare_avatar_image_with_png_budget(&rgba_png, reencoded.bytes.len() - 1).unwrap();
        assert!(reencode_fallback.bytes.starts_with(&[0xff, 0xd8, 0xff]));
        assert_eq!(
            (reencode_fallback.width, reencode_fallback.height),
            (128, 128)
        );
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
    fn legacy_avatar_jpeg_downscales_to_1440_and_flattens_png() {
        let big_png = make_png(2560, 2000, 128);
        let legacy = prepare_legacy_avatar_jpeg(&big_png).unwrap();
        assert_eq!((legacy.width, legacy.height), (1440, 1125));
        assert!(legacy.bytes.starts_with(&[0xff, 0xd8, 0xff]));

        let small_png = make_png(640, 640, 255);
        let small_legacy = prepare_legacy_avatar_jpeg(&small_png).unwrap();
        assert_eq!((small_legacy.width, small_legacy.height), (640, 640));
        assert!(small_legacy.bytes.starts_with(&[0xff, 0xd8, 0xff]));
    }

    #[test]
    fn contact_remark_image_is_a_fitted_jpeg_without_metadata() {
        let prepared = prepare_contact_remark_image(&make_png(2560, 2000, 128)).unwrap();
        assert_eq!((prepared.width, prepared.height), (1440, 1125));
        assert!(prepared.bytes.starts_with(&[0xff, 0xd8, 0xff]));
        assert!(!prepared.bytes.windows(6).any(|w| w == b"Exif\0\0"));
        assert!(prepare_contact_remark_image(b"not an image").is_err());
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
