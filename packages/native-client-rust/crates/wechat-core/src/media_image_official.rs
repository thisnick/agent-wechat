//! Outbound image copies made the way the official clients make them
//! (`ImageVariantSizing::Official`).
//!
//! - **Original:** a JPEG or PNG source unchanged. Any other format becomes a full-resolution
//!   JPEG.
//! - **Standard:** a JPEG with a short edge of at most 1,080 px and at most 10.24 MP, at
//!   quality 60. A JPEG or PNG source is kept unchanged when that JPEG would save less than 10%
//!   of its size.
//! - **Thumbnail:** a quality-70 JPEG that fits in 180 x 180 px. An image more than 2.2 times
//!   as long as it is wide is first cropped to 16:9 around its centre.
//!
//! Every JPEG fills transparent areas with white. Standard and thumbnail copies are drawn
//! upright from the source's EXIF orientation.
use super::{decode_send_image, source_orientation, ImageCopies};
use anyhow::{bail, Result};
use image::{DynamicImage, ImageFormat, RgbImage};
use wechat_error::codes;

/// Short edge of the standard copy.
const STANDARD_SHORT_EDGE: u32 = 1080;
/// Most pixels in the standard copy.
const STANDARD_MAX_PIXELS: u64 = 10_240_000;
/// JPEG quality of the standard copy.
const STANDARD_QUALITY: u8 = 60;
/// The source is kept as the standard copy when re-encoding saves less than this percentage.
const KEEP_SOURCE_BELOW_SAVING_PERCENT: usize = 10;
/// Box the thumbnail fits in.
const THUMBNAIL_EDGE: u32 = 180;
/// JPEG quality of the thumbnail.
const THUMBNAIL_QUALITY: u8 = 70;
/// Long edge over short edge above which the thumbnail is cropped to 16:9 first.
const THUMBNAIL_LONG_ASPECT: f64 = 2.2;
/// Largest thumbnail before falling back to lower qualities.
const THUMBNAIL_MAX_BYTES: usize = 32_768;

/// Make the copies of `bytes` that were not supplied, and its original when `with_original`.
pub(super) fn official_image_copies(
    bytes: &[u8],
    standard: Option<Vec<u8>>,
    thumbnail: Option<Vec<u8>>,
    with_original: bool,
) -> Result<ImageCopies> {
    let format = image::guess_format(bytes)?;
    let decoded = decode_send_image(bytes)?;
    let original = if !with_original {
        None
    } else if keeps_source(format) {
        Some(bytes.to_vec())
    } else {
        Some(full_resolution_jpeg(&decoded)?)
    };
    let mut upright = DynamicImage::ImageRgb8(on_white(decoded));
    upright.apply_orientation(source_orientation(bytes));
    Ok(ImageCopies {
        original,
        standard: match standard {
            Some(supplied) => supplied,
            None => standard_copy(bytes, format, &upright)?,
        },
        thumbnail: match thumbnail {
            Some(supplied) => supplied,
            None => thumbnail_copy(&upright)?,
        },
    })
}

/// Formats every recipient can show, which are sent without re-encoding where allowed.
fn keeps_source(format: ImageFormat) -> bool {
    matches!(format, ImageFormat::Jpeg | ImageFormat::Png)
}

/// The pixels of `image` with transparent areas filled with white.
pub(crate) fn on_white(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let rgba = image.into_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let a = u16::from(a);
        let blend = |c: u8| ((u16::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
        image::Rgb([blend(r), blend(g), blend(b)])
    })
}

fn encode_jpeg(pixels: &RgbImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(pixels)?;
    Ok(out)
}

/// A source with no JPEG or PNG to keep, converted once at its full resolution.
fn full_resolution_jpeg(decoded: &DynamicImage) -> Result<Vec<u8>> {
    let pixels = on_white(decoded.clone());
    for quality in [95, 90, 85, 75] {
        let out = encode_jpeg(&pixels, quality)?;
        if out.len() <= wechat_protocol::media::MAX_NATIVE_UPLOAD_BYTES {
            return Ok(out);
        }
    }
    bail!(codes::UNSUPPORTED_IMAGE_SIZE)
}

/// Dimensions of the standard copy of a `width` x `height` image. It is never enlarged.
fn standard_dimensions(width: u32, height: u32) -> (u32, u32) {
    let short = width.min(height);
    let mut scale = if short > STANDARD_SHORT_EDGE {
        f64::from(STANDARD_SHORT_EDGE) / f64::from(short)
    } else {
        1.0
    };
    let pixels = f64::from(width) * f64::from(height) * scale * scale;
    if pixels > STANDARD_MAX_PIXELS as f64 {
        scale *= (STANDARD_MAX_PIXELS as f64 / pixels).sqrt();
    }
    let edge = |n: u32| ((f64::from(n) * scale).floor() as u32).clamp(1, n);
    (edge(width), edge(height))
}

fn standard_copy(source: &[u8], format: ImageFormat, upright: &DynamicImage) -> Result<Vec<u8>> {
    let (width, height) = standard_dimensions(upright.width(), upright.height());
    let resized = if (width, height) == (upright.width(), upright.height()) {
        upright.to_rgb8()
    } else {
        upright.thumbnail_exact(width, height).into_rgb8()
    };
    let jpeg = encode_jpeg(&resized, STANDARD_QUALITY)?;
    let saved = source.len().saturating_sub(jpeg.len());
    if keeps_source(format) && saved * 100 < KEEP_SOURCE_BELOW_SAVING_PERCENT * source.len() {
        return Ok(source.to_vec());
    }
    Ok(jpeg)
}

/// The part of a `width` x `height` image the thumbnail shows, as `(x, y, width, height)`.
fn thumbnail_crop(width: u32, height: u32) -> (u32, u32, u32, u32) {
    let (long, short) = (width.max(height), width.min(height));
    if f64::from(long) <= THUMBNAIL_LONG_ASPECT * f64::from(short) {
        return (0, 0, width, height);
    }
    let kept = (u64::from(short) * 16 / 9).min(u64::from(long)) as u32;
    if width > height {
        ((width - kept) / 2, 0, kept, height)
    } else {
        (0, (height - kept) / 2, width, kept)
    }
}

/// Dimensions that fit `width` x `height` in `edge` x `edge` without enlarging it.
fn fit_inside(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= edge {
        return (width, height);
    }
    let scale = |n: u32| ((u64::from(n) * u64::from(edge) / u64::from(long)) as u32).max(1);
    (scale(width), scale(height))
}

fn thumbnail_copy(upright: &DynamicImage) -> Result<Vec<u8>> {
    let (x, y, width, height) = thumbnail_crop(upright.width(), upright.height());
    let cropped = upright.crop_imm(x, y, width, height);
    let (width, height) = fit_inside(width, height, THUMBNAIL_EDGE);
    let pixels = cropped.thumbnail_exact(width, height).into_rgb8();
    for quality in [THUMBNAIL_QUALITY, 55, 40] {
        let out = encode_jpeg(&pixels, quality)?;
        if out.len() <= THUMBNAIL_MAX_BYTES {
            return Ok(out);
        }
    }
    bail!(codes::UNSUPPORTED_IMAGE_SIZE)
}

#[cfg(test)]
#[path = "media_image_official_tests.rs"]
mod tests;
