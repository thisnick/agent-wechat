//! Preparing outbound image variants (original, standard, thumbnail) within
//! bounded decode dimensions and memory.
use crate::media_types::{ImageSendQuality, MAX_ORDINARY_SOURCE_BYTES};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use wechat_error::codes;

#[path = "media_image_official.rs"]
mod official;

/// How a send job made its image copies, kept with the job so that its copies can be made
/// again byte for byte after an upload.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub(crate) enum ImageVariantSizing {
    /// The first recipe, which could enlarge small images.
    #[default]
    Legacy,
    /// The first recipe without enlarging.
    DownscaleOnly,
    /// The official clients' sizes, formats and white background; see `media_image_official.rs`.
    /// Kept for jobs uploaded before lossless PNG metadata stripping was introduced.
    Official,
    /// Official clients' recipe with lossless metadata stripping for unresized PNG standard copies.
    OfficialStripPng,
}

/// Maximum edge accepted when decoding an outbound image or Favorites note picture.
/// Matches `wechat-media`'s still JPEG/PNG inspection limit; total pixel and
/// allocation bounds remain the primary memory guards.
pub(crate) const MAX_SEND_IMAGE_EDGE: u32 = 32_768;

/// Maximum decode buffer allocation for outbound images and Favorites note pictures.
pub(crate) const MAX_SEND_IMAGE_ALLOC: u64 = 128 * 1024 * 1024;

/// Decode limits shared by outbound chat images and Favorites note pictures.
/// Header-only reads omit `max_alloc` for JPEGs so valid >16.77 MP camera
/// JPEGs still reach the IDCT-scaling path.
pub(crate) fn send_image_limits(
    format: Option<image::ImageFormat>,
    header_only: bool,
) -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SEND_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_SEND_IMAGE_EDGE);
    if !(header_only && format == Some(image::ImageFormat::Jpeg)) {
        limits.max_alloc = Some(MAX_SEND_IMAGE_ALLOC);
    }
    limits
}

/// The copies of one outbound image. `original` is `None` when none is sent.
pub(crate) struct ImageCopies {
    pub(crate) original: Option<Vec<u8>>,
    pub(crate) standard: Vec<u8>,
    pub(crate) thumbnail: Vec<u8>,
}

#[cfg(test)]
impl ImageCopies {
    /// `(original, standard, thumbnail)` of a recipe that made an original.
    pub(crate) fn parts(self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        (self.original.unwrap(), self.standard, self.thumbnail)
    }
}

/// Build the copies of an outbound image with `sizing`'s recipe, using a supplied standard or
/// thumbnail JPEG in place of the one it would make.
pub(crate) fn image_variants(
    bytes: &[u8],
    standard: Option<Vec<u8>>,
    thumbnail: Option<Vec<u8>>,
    sizing: ImageVariantSizing,
    quality: ImageSendQuality,
) -> Result<ImageCopies> {
    let standard = standard.map(supplied_jpeg).transpose()?;
    let thumbnail = thumbnail.map(supplied_jpeg).transpose()?;
    match sizing {
        ImageVariantSizing::Official => {
            let with_original = quality == ImageSendQuality::Original;
            return official::official_image_copies_legacy_png(
                bytes,
                standard,
                thumbnail,
                with_original,
            );
        }
        ImageVariantSizing::OfficialStripPng => {
            let with_original = quality == ImageSendQuality::Original;
            return official::official_image_copies(bytes, standard, thumbnail, with_original);
        }
        ImageVariantSizing::Legacy | ImageVariantSizing::DownscaleOnly => {}
    }
    let decoded = decode_send_image(bytes)?;
    let (original, original_image) = match quality {
        ImageSendQuality::Original => {
            let original = original_image_variant(bytes, &decoded)?;
            // The previews come from the decoded source, which a large photo has
            // already reduced, and are drawn upright because the unchanged
            // original keeps its EXIF orientation.
            let mut upright = decoded;
            upright.apply_orientation(source_orientation(bytes));
            (original, upright)
        }
        ImageSendQuality::Standard => {
            if bytes.len() <= 65520
                && image::guess_format(bytes)? == image::ImageFormat::Jpeg
                && wechat_protocol::media::inspect_image(bytes).is_ok()
            {
                // Reuse the bounded decode instead of re-decoding the raw JPEG
                // without limits: a compressible >16.77 MP JPEG under 65,520 bytes
                // was already IDCT-scaled by `decode_send_image`.
                (bytes.to_vec(), decoded)
            } else {
                let original = fit_jpeg(&decoded, 1280, 65520, sizing)?;
                let original_image = decode_send_image(&original)?;
                (original, original_image)
            }
        }
    };
    let standard = match standard {
        Some(s) => s,
        None => fit_jpeg(&original_image, 640, 65520, sizing)?,
    };
    let thumbnail = match thumbnail {
        Some(s) => s,
        None => {
            let standard_image = decode_send_image(&standard)?;
            fit_jpeg(&standard_image, 160, 65520, sizing)?
        }
    };
    Ok(ImageCopies {
        original: Some(original),
        standard,
        thumbnail,
    })
}

/// A standard or thumbnail copy the caller supplied: a JPEG of at most 65,520 bytes.
fn supplied_jpeg(raw: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(
        raw.len() <= 65520 && image::guess_format(&raw)? == image::ImageFormat::Jpeg,
        codes::UNSUPPORTED_IMAGE_VARIANT
    );
    wechat_protocol::media::inspect_image(&raw)?;
    Ok(raw)
}

/// The original copy of an `original` image send. A JPEG source is sent
/// unchanged, whatever its resolution. Another format has no JPEG to keep, so
/// it is converted once at its full resolution.
fn original_image_variant(bytes: &[u8], decoded: &image::DynamicImage) -> Result<Vec<u8>> {
    if image::guess_format(bytes)? == image::ImageFormat::Jpeg {
        return Ok(bytes.to_vec());
    }
    let pixels = decoded.to_rgb8();
    for quality in [95, 90, 85, 75] {
        let mut out = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&pixels)?;
        if out.len() <= wechat_protocol::media::MAX_NATIVE_UPLOAD_BYTES {
            return Ok(out);
        }
    }
    bail!(codes::UNSUPPORTED_IMAGE_SIZE)
}

/// EXIF orientation of the source, or upright when it records none.
fn source_orientation(bytes: &[u8]) -> image::metadata::Orientation {
    use image::ImageDecoder;
    let Ok(mut reader) = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()
    else {
        return image::metadata::Orientation::NoTransforms;
    };
    let limits = send_image_limits(reader.format(), true);
    reader.limits(limits);
    reader
        .into_decoder()
        .ok()
        .and_then(|mut decoder| decoder.orientation().ok())
        .unwrap_or(image::metadata::Orientation::NoTransforms)
}

pub(crate) fn image_decode_error(error: image::ImageError) -> anyhow::Error {
    anyhow::anyhow!(match error {
        image::ImageError::Limits(_) => codes::IMAGE_DECODE_LIMIT,
        image::ImageError::Unsupported(_) => codes::UNSUPPORTED_MEDIA,
        _ => codes::IMAGE_DECODE_FAILED,
    })
}

pub(super) fn decode_send_image(bytes: &[u8]) -> Result<image::DynamicImage> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_ORDINARY_SOURCE_BYTES,
        codes::SOURCE_SIZE_LIMIT
    );
    let format = image::guess_format(bytes).map_err(image_decode_error)?;
    let mut dim_reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    dim_reader.limits(send_image_limits(Some(format), true));
    let (width, height) = dim_reader.into_dimensions().map_err(image_decode_error)?;
    let pixels = u64::from(width) * u64::from(height);
    ensure!(
        width > 0 && height > 0 && width <= MAX_SEND_IMAGE_EDGE && height <= MAX_SEND_IMAGE_EDGE,
        codes::IMAGE_DECODE_LIMIT
    );
    if format == image::ImageFormat::Jpeg && pixels > 16_777_216 {
        // Bound source/coefficient work separately from the reduced pixel buffer.
        // JPEG IDCT scaling avoids allocating a full 50 MP RGB image just to
        // resize it to the existing 1280-pixel send representation.
        ensure!(pixels <= 64_000_000, codes::IMAGE_DECODE_LIMIT);
        return decode_large_send_jpeg(bytes);
    }
    ensure!(pixels <= 16_777_216, codes::IMAGE_DECODE_LIMIT);
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    reader.limits(send_image_limits(Some(format), false));
    reader.decode().map_err(image_decode_error)
}

fn decode_large_send_jpeg(bytes: &[u8]) -> Result<image::DynamicImage> {
    use jpeg_decoder::PixelFormat;

    let failure = |_| anyhow::anyhow!(codes::IMAGE_DECODE_FAILED);
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_max_decoding_buffer_size(MAX_SEND_IMAGE_ALLOC as usize);
    decoder.read_info().map_err(failure)?;
    let info = decoder.info().context(codes::IMAGE_DECODE_FAILED)?;
    ensure!(
        matches!(info.pixel_format, PixelFormat::L8 | PixelFormat::RGB24),
        codes::UNSUPPORTED_MEDIA
    );
    let (width, height) = decoder.scale(1280, 1280).map_err(failure)?;
    let (width, height) = (u32::from(width), u32::from(height));
    ensure!(
        u64::from(width) * u64::from(height) <= 16_777_216,
        codes::IMAGE_DECODE_LIMIT
    );
    let pixels = decoder.decode().map_err(failure)?;
    match info.pixel_format {
        PixelFormat::L8 => {
            image::GrayImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageLuma8)
        }
        PixelFormat::RGB24 => {
            image::RgbImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageRgb8)
        }
        _ => unreachable!(),
    }
    .context(codes::IMAGE_DECODE_FAILED)
}

pub(crate) fn fit_jpeg(
    image: &image::DynamicImage,
    max_edge: u32,
    max_bytes: usize,
    sizing: ImageVariantSizing,
) -> Result<Vec<u8>> {
    let input_edge = match sizing {
        ImageVariantSizing::Legacy => u32::MAX,
        ImageVariantSizing::DownscaleOnly
        | ImageVariantSizing::Official
        | ImageVariantSizing::OfficialStripPng => image.width().max(image.height()),
    };
    for edge in [max_edge, max_edge / 2, max_edge / 4, max_edge / 8] {
        let edge = edge.max(1).min(input_edge);
        let resized = image.thumbnail(edge, edge).to_rgb8();
        for quality in [85, 70, 55, 40] {
            let mut bytes = vec![];
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
                .encode_image(&resized)?;
            if bytes.len() <= max_bytes {
                return Ok(bytes);
            }
        }
    }
    bail!(codes::UNSUPPORTED_IMAGE_SIZE)
}

#[cfg(test)]
#[path = "media_image_tests.rs"]
mod tests;
