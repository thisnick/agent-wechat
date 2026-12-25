//! Outbound image copies made the way the official clients make them
//! (`ImageVariantSizing::OfficialStripPng`, plus `ImageVariantSizing::Official` for older jobs).
//!
//! - **Original:** a JPEG or PNG source unchanged, when the readback check after the upload
//!   accepts it. Any other source becomes a full-resolution JPEG.
//! - **Standard:** a JPEG with a short edge of at most 1,080 px and at most 10.24 MP, at
//!   quality 60. A PNG that needs no resizing stays a PNG when that JPEG would save less than
//!   10% of its size; upright 8-bit-or-less PNGs first try stripping ancillary metadata chunks and
//!   trailing bytes without re-encoding (preserving palette and optimized streams), and if that
//!   copy loses to JPEG (for example a weakly compressed PNG), or for rotated/16-bit PNGs, fall
//!   back to an 8-bit re-encode without metadata without growing past the stripped copy. A JPEG
//!   source is always re-encoded, so the standard copy carries none of its camera or location
//!   details.
//! - **Thumbnail:** a quality-70 JPEG that fits in 180 x 180 px. An image more than 2.2 times
//!   as long as it is wide is first cropped to 16:9 around its centre. A supplied standard copy
//!   without a thumbnail is previewed from that copy.
//!
//! Every JPEG fills transparent areas with white. Copies other than an unchanged original are
//! drawn upright from the source's EXIF orientation.
use super::{decode_send_image, source_orientation, ImageCopies};
use anyhow::{bail, Result};
use image::{imageops, metadata::Orientation, DynamicImage, ImageFormat, RgbImage};
use wechat_error::codes;
use wechat_protocol::media::{inspect_image, MAX_NATIVE_UPLOAD_BYTES};

/// Standard 8-byte PNG file signature.
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Short edge of the standard copy.
const STANDARD_SHORT_EDGE: u32 = 1080;
/// Most pixels in the standard copy.
const STANDARD_MAX_PIXELS: u64 = 10_240_000;
/// JPEG quality of the standard copy.
const STANDARD_QUALITY: u8 = 60;
/// A PNG stays the standard copy when its JPEG saves less than this percentage.
const KEEP_PNG_BELOW_SAVING_PERCENT: usize = 10;
/// Largest PNG kept as the standard copy: the Linux client's limit for that copy.
const KEEP_PNG_MAX_BYTES: usize = 3_135_488;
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
    official_image_copies_with(bytes, standard, thumbnail, with_original, true)
}

/// Legacy `ImageVariantSizing::Official` recipe that always compares against re-encoded `clean_png`,
/// kept so already-uploaded pre-upgrade jobs regenerate identical bytes during profile projection.
pub(super) fn official_image_copies_legacy_png(
    bytes: &[u8],
    standard: Option<Vec<u8>>,
    thumbnail: Option<Vec<u8>>,
    with_original: bool,
) -> Result<ImageCopies> {
    official_image_copies_with(bytes, standard, thumbnail, with_original, false)
}

fn official_image_copies_with(
    bytes: &[u8],
    standard: Option<Vec<u8>>,
    thumbnail: Option<Vec<u8>>,
    with_original: bool,
    strip_png: bool,
) -> Result<ImageCopies> {
    let format = image::guess_format(bytes)?;
    let orientation = source_orientation(bytes);
    let mut upright = decode_send_image(bytes)?;
    upright.apply_orientation(orientation);
    let flat = on_white(&upright);
    let original = match with_original {
        false => None,
        true if sendable_unchanged(bytes, format) => Some(bytes.to_vec()),
        true => Some(full_resolution_jpeg(&flat)?),
    };
    let thumbnail = match (thumbnail, &standard) {
        (Some(supplied), _) => supplied,
        (None, Some(supplied)) => {
            let mut preview = decode_send_image(supplied)?;
            preview.apply_orientation(source_orientation(supplied));
            thumbnail_copy(&on_white(&preview))?
        }
        (None, None) => thumbnail_copy(&flat)?,
    };
    let standard = match standard {
        Some(supplied) => supplied,
        None => standard_copy(bytes, format, orientation, upright, &flat, strip_png)?,
    };
    Ok(ImageCopies {
        original,
        standard,
        thumbnail,
    })
}

/// Whether `bytes` can be uploaded as it is: a JPEG or PNG that the readback check accepts.
fn sendable_unchanged(bytes: &[u8], format: ImageFormat) -> bool {
    matches!(format, ImageFormat::Jpeg | ImageFormat::Png)
        && bytes.len() <= MAX_NATIVE_UPLOAD_BYTES
        && inspect_image(bytes).is_ok()
}

/// The pixels of `image` with transparent areas filled with white.
fn on_white(image: &DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.to_rgb8();
    }
    let rgba = image.to_rgba8();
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

/// A source that cannot be sent unchanged, converted once at its full resolution.
fn full_resolution_jpeg(flat: &RgbImage) -> Result<Vec<u8>> {
    for quality in [95, 90, 85, 75] {
        let out = encode_jpeg(flat, quality)?;
        if out.len() <= MAX_NATIVE_UPLOAD_BYTES {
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

fn should_keep_png(png: &[u8], jpeg: &[u8]) -> bool {
    let png_len = png.len() as u64;
    let saved = png_len.saturating_sub(jpeg.len() as u64);
    saved * 100 < (KEEP_PNG_BELOW_SAVING_PERCENT as u64) * png_len
        && png.len() <= KEEP_PNG_MAX_BYTES
        && inspect_image(png).is_ok()
}

enum StrippedPng {
    /// Metadata-stripped PNG within `KEEP_PNG_MAX_BYTES`.
    Clean(Vec<u8>),
    /// Pixel/palette chunks alone exceed `KEEP_PNG_MAX_BYTES`.
    TooLarge,
    /// Unsupported bit depth, unknown critical chunk, or malformed structure: fall back to re-encoding.
    Fallback,
}

fn valid_8bit_png_header(ihdr: &[u8]) -> Option<(u8, u8)> {
    if ihdr.len() != 13 || ihdr[10] != 0 || ihdr[11] != 0 || ihdr[12] > 1 {
        return None;
    }
    let (bit_depth, color_type) = (ihdr[8], ihdr[9]);
    let supported = match color_type {
        0 | 3 => matches!(bit_depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => bit_depth == 8,
        _ => false,
    };
    supported.then_some((bit_depth, color_type))
}

fn valid_trns_len(color_type: u8, len: usize, saw_plte: bool, plte_entries: usize) -> bool {
    match color_type {
        0 => len == 2,
        2 => len == 6,
        3 => saw_plte && len >= 1 && len <= plte_entries,
        _ => false,
    }
}

/// Remove ancillary metadata chunks and any trailing bytes after `IEND` from an upright 8-bit (or
/// lower) PNG while keeping its encoded image chunks (`IHDR`, indexed `PLTE`, `tRNS`, `IDAT`,
/// `IEND`). Verifies the CRC-32 of every kept chunk and bails out as soon as kept bytes exceed
/// `KEEP_PNG_MAX_BYTES`.
fn strip_png_metadata(source: &[u8]) -> StrippedPng {
    if !source.starts_with(PNG_SIGNATURE) {
        return StrippedPng::Fallback;
    }
    let mut out = Vec::with_capacity(source.len().min(256 * 1024));
    out.extend_from_slice(PNG_SIGNATURE);

    let mut pos = PNG_SIGNATURE.len();
    let mut header: Option<(u8, u8)> = None;
    let mut plte_entries = 0usize;
    let mut saw_plte = false;
    let mut saw_trns = false;
    let mut saw_idat = false;
    let mut saw_post_idat = false;

    while pos < source.len() {
        let Some(head) = pos.checked_add(8).and_then(|end| source.get(pos..end)) else {
            return StrippedPng::Fallback;
        };
        let len_u32 = u32::from_be_bytes(head[..4].try_into().unwrap());
        if len_u32 > i32::MAX as u32 {
            return StrippedPng::Fallback;
        }
        let len = len_u32 as usize;
        let kind_start = pos + 4;
        let data_start = pos + 8;
        let Some(data_end) = data_start.checked_add(len) else {
            return StrippedPng::Fallback;
        };
        let Some(chunk_end) = data_end.checked_add(4) else {
            return StrippedPng::Fallback;
        };
        let Some(chunk) = source.get(pos..chunk_end) else {
            return StrippedPng::Fallback;
        };
        let kind: &[u8; 4] = head[4..8].try_into().unwrap();
        let data = &source[data_start..data_end];
        let crc_ok = || {
            let stored = u32::from_be_bytes(source[data_end..chunk_end].try_into().unwrap());
            crc32fast::hash(&source[kind_start..data_end]) == stored
        };

        let keep = match kind {
            b"IHDR" => {
                if header.is_some() || !crc_ok() {
                    return StrippedPng::Fallback;
                }
                let Some(parsed) = valid_8bit_png_header(data) else {
                    return StrippedPng::Fallback;
                };
                header = Some(parsed);
                true
            }
            b"PLTE" => {
                let Some((bit_depth, color_type)) = header else {
                    return StrippedPng::Fallback;
                };
                if saw_plte || saw_idat || saw_trns {
                    return StrippedPng::Fallback;
                }
                if color_type == 3 {
                    let max_entries = (1usize << bit_depth).min(256);
                    if data.is_empty()
                        || !data.len().is_multiple_of(3)
                        || data.len() / 3 > max_entries
                        || !crc_ok()
                    {
                        return StrippedPng::Fallback;
                    }
                    plte_entries = data.len() / 3;
                    saw_plte = true;
                    true
                } else if matches!(color_type, 2 | 6) {
                    // Optional suggested quantization palette on truecolor PNGs: drop it.
                    saw_plte = true;
                    false
                } else {
                    return StrippedPng::Fallback;
                }
            }
            b"tRNS" => {
                let Some((_, color_type)) = header else {
                    return StrippedPng::Fallback;
                };
                if saw_idat
                    || saw_trns
                    || !valid_trns_len(color_type, data.len(), saw_plte, plte_entries)
                    || !crc_ok()
                {
                    return StrippedPng::Fallback;
                }
                saw_trns = true;
                true
            }
            b"IDAT" => {
                let Some((_, color_type)) = header else {
                    return StrippedPng::Fallback;
                };
                if saw_post_idat || (color_type == 3 && !saw_plte) || !crc_ok() {
                    return StrippedPng::Fallback;
                }
                saw_idat = true;
                true
            }
            b"IEND" => {
                let Some((_, color_type)) = header else {
                    return StrippedPng::Fallback;
                };
                if !data.is_empty() || !saw_idat || (color_type == 3 && !saw_plte) || !crc_ok() {
                    return StrippedPng::Fallback;
                }
                if out.len().saturating_add(chunk.len()) > KEEP_PNG_MAX_BYTES {
                    return StrippedPng::TooLarge;
                }
                out.extend_from_slice(chunk);
                return StrippedPng::Clean(out);
            }
            _ => {
                if header.is_none() || (kind[0] & 0x20 == 0) {
                    return StrippedPng::Fallback;
                }
                if saw_idat {
                    saw_post_idat = true;
                }
                false
            }
        };

        if keep {
            if out.len().saturating_add(chunk.len()) > KEEP_PNG_MAX_BYTES {
                return StrippedPng::TooLarge;
            }
            out.extend_from_slice(chunk);
        }
        pos = chunk_end;
    }

    StrippedPng::Fallback
}

fn standard_copy(
    source: &[u8],
    format: ImageFormat,
    orientation: Orientation,
    upright: DynamicImage,
    flat: &RgbImage,
    strip_png: bool,
) -> Result<Vec<u8>> {
    let (width, height) = standard_dimensions(flat.width(), flat.height());
    if (width, height) != flat.dimensions() {
        return encode_jpeg(&imageops::thumbnail(flat, width, height), STANDARD_QUALITY);
    }
    let jpeg = encode_jpeg(flat, STANDARD_QUALITY)?;
    if format != ImageFormat::Png {
        return Ok(jpeg);
    }
    if !strip_png {
        if source.len() > KEEP_PNG_MAX_BYTES {
            return Ok(jpeg);
        }
        let png = clean_png(upright)?;
        return Ok(if should_keep_png(&png, &jpeg) {
            png
        } else {
            jpeg
        });
    }
    let mut max_reencoded_png = None;
    if orientation == Orientation::NoTransforms {
        match strip_png_metadata(source) {
            StrippedPng::Clean(png) if should_keep_png(&png, &jpeg) => return Ok(png),
            StrippedPng::Clean(stripped) => {
                max_reencoded_png = Some(stripped.len());
            }
            StrippedPng::TooLarge => return Ok(jpeg),
            StrippedPng::Fallback => {}
        }
    }
    let png = clean_png(upright)?;
    Ok(
        if max_reencoded_png.is_none_or(|limit| png.len() <= limit) && should_keep_png(&png, &jpeg)
        {
            png
        } else {
            jpeg
        },
    )
}

/// `image` as an 8-bit PNG with no metadata.
fn clean_png(image: DynamicImage) -> Result<Vec<u8>> {
    let image = match image {
        DynamicImage::ImageLuma8(_)
        | DynamicImage::ImageLumaA8(_)
        | DynamicImage::ImageRgb8(_)
        | DynamicImage::ImageRgba8(_) => image,
        other if other.color().has_alpha() => DynamicImage::ImageRgba8(other.into_rgba8()),
        other => DynamicImage::ImageRgb8(other.into_rgb8()),
    };
    let mut out = std::io::Cursor::new(vec![]);
    image.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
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

fn thumbnail_copy(flat: &RgbImage) -> Result<Vec<u8>> {
    let (x, y, width, height) = thumbnail_crop(flat.width(), flat.height());
    let (fit_width, fit_height) = fit_inside(width, height, THUMBNAIL_EDGE);
    let cropped = imageops::crop_imm(flat, x, y, width, height);
    let pixels = imageops::thumbnail(&*cropped, fit_width, fit_height);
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
