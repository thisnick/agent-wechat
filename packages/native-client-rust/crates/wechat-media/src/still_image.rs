//! Extended still-image inspection for high-resolution stills and large photos.

use crate::{inspect_image as upstream_inspect_image, ImageInspection, MAX_IMAGE_BYTES};
use anyhow::{ensure, Result};
use image::{ImageDecoder, ImageFormat};
use std::io::Cursor;

const IOS_STILL_EDGE: u32 = 32_768;
const IOS_STILL_PIXELS: u64 = 32_000_000;

/// Inspect an image, allowing iOS high-resolution still PNG/JPEG/WebP bounds
/// (up to 32768px edge and 32MP) while preserving upstream animated limits.
pub fn inspect_still_image(bytes: &[u8]) -> Result<ImageInspection> {
    if let Ok(info) = upstream_inspect_image(bytes) {
        return Ok(info);
    }
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
        "image_size_limit"
    );
    let format = image::guess_format(bytes).map_err(|_| anyhow::anyhow!("image_decode_limit"))?;
    match format {
        ImageFormat::Jpeg => {
            ensure!(
                bytes.len() >= 4 && bytes[0..2] == [0xFF, 0xD8] && bytes.ends_with(&[0xFF, 0xD9]),
                "image_decode_limit"
            );
            let mut dec = image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes))?;
            let (width, height) = dec.dimensions();
            ensure!(
                width > 0
                    && height > 0
                    && width <= IOS_STILL_EDGE
                    && height <= IOS_STILL_EDGE
                    && u64::from(width) * u64::from(height) <= IOS_STILL_PIXELS,
                "image_decode_limit"
            );
            dec.set_limits(image::Limits::no_limits())?;
            let mut buf = vec![0u8; dec.total_bytes() as usize];
            dec.read_image(&mut buf)?;
            Ok(ImageInspection {
                content_type: "image/jpeg".to_owned(),
                width,
                height,
                frames: 1,
                animation_preserved: false,
            })
        }
        ImageFormat::Png => {
            let dec = image::codecs::png::PngDecoder::new(Cursor::new(bytes))?;
            ensure!(!dec.is_apng()?, "image_decode_limit");
            let (width, height) = dec.dimensions();
            ensure!(
                width > 0
                    && height > 0
                    && width <= IOS_STILL_EDGE
                    && height <= IOS_STILL_EDGE
                    && u64::from(width) * u64::from(height) <= IOS_STILL_PIXELS,
                "image_decode_limit"
            );
            Ok(ImageInspection {
                content_type: "image/png".to_owned(),
                width,
                height,
                frames: 1,
                animation_preserved: false,
            })
        }
        ImageFormat::WebP => {
            let dec = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))?;
            ensure!(!dec.has_animation(), "image_decode_limit");
            let (width, height) = dec.dimensions();
            ensure!(
                width > 0
                    && height > 0
                    && width <= IOS_STILL_EDGE
                    && height <= IOS_STILL_EDGE
                    && u64::from(width) * u64::from(height) <= IOS_STILL_PIXELS,
                "image_decode_limit"
            );
            Ok(ImageInspection {
                content_type: "image/webp".to_owned(),
                width,
                height,
                frames: 1,
                animation_preserved: false,
            })
        }
        _ => Err(anyhow::anyhow!("image_decode_limit")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_and_unknown_image_bytes() {
        assert!(inspect_still_image(b"").is_err());
        assert!(inspect_still_image(b"not-an-image").is_err());
    }
}
