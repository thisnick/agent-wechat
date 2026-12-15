//! Static PNG stickers that keep their alpha channel. GIF pixels are either
//! fully transparent or fully opaque, so a PNG stays a PNG whenever the result
//! fits [`MAX_STICKER_BYTES`]. No metadata beyond fixed-size color and density
//! hints is passed on.
use crate::stickers::{contain, png, PreparedStickerImage, MAX_STICKER_BYTES, PREVIEW_EDGE};
use anyhow::{bail, Result};

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// How much of a PNG's own encoding can be sent unchanged.
enum Source {
    /// Only pixel, palette and transparency chunks plus fixed-size color and
    /// density hints (`pHYs`, `sRGB`, `gAMA`, `cHRM`).
    Keep,
    /// The input without its other ancillary chunks, such as text, EXIF, ICC
    /// profiles and timestamps. Pixel data and every kept chunk are unchanged.
    Strip(Vec<u8>),
    /// An unknown critical chunk or bytes after `IEND`. The pixels are decoded
    /// and encoded again, which leaves both behind.
    Reencode,
}

/// Sort the input's chunks. An animation control (`acTL`) refuses the input
/// instead of flattening an animated PNG to its default image.
fn classify(bytes: &[u8]) -> Result<Source> {
    let Some(mut rest) = bytes.strip_prefix(SIGNATURE) else {
        return Ok(Source::Reencode);
    };
    let mut kept = SIGNATURE.to_vec();
    let mut stripped = false;
    while let Some(header) = rest.get(..8) {
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let Some(chunk) = length.checked_add(12).and_then(|end| rest.get(..end)) else {
            return Ok(Source::Reencode);
        };
        let kind = &header[4..8];
        rest = &rest[chunk.len()..];
        match (kind, length) {
            (b"acTL", _) => bail!("sticker_input_unsupported"),
            (b"IEND", 0) if rest.is_empty() => {
                if !stripped {
                    return Ok(Source::Keep);
                }
                kept.extend_from_slice(chunk);
                return Ok(Source::Strip(kept));
            }
            (b"IEND", _) => return Ok(Source::Reencode),
            (b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT", _)
            | (b"pHYs", 9)
            | (b"sRGB", 1)
            | (b"gAMA", 4)
            | (b"cHRM", 32) => kept.extend_from_slice(chunk),
            // A lowercase first letter marks an ancillary chunk, which decoders
            // may ignore, so leaving it out cannot change the pixels.
            _ if kind[0].is_ascii_lowercase() => stripped = true,
            _ => return Ok(Source::Reencode),
        }
    }
    Ok(Source::Reencode)
}

/// Prepare a static PNG, shrunk to fit `resize` when given, as a PNG. Returns
/// `None` when even a new encoding is over [`MAX_STICKER_BYTES`]; the caller
/// then encodes a GIF, as it does for other still images.
pub(crate) fn prepare(bytes: &[u8], resize: Option<u32>) -> Result<Option<PreparedStickerImage>> {
    let source = classify(bytes)?;
    let decoded = image::load_from_memory(bytes)?.into_rgba8();
    let pixels = match resize {
        Some(edge) => contain(&decoded, edge),
        None => decoded,
    };
    let preview = png(contain(&pixels, PREVIEW_EDGE))?;
    let own = match (source, resize) {
        (Source::Keep, None) => Some((bytes.to_vec(), None)),
        (Source::Strip(stripped), None) => Some((stripped, Some("strip_metadata"))),
        _ => None,
    };
    let mut transformations: Vec<String> = resize
        .map(|_| "resize_contain".into())
        .into_iter()
        .collect();
    let output = match own.filter(|(own, _)| own.len() <= MAX_STICKER_BYTES) {
        Some((own, step)) => {
            transformations.extend(step.map(String::from));
            own
        }
        None => {
            transformations.push("encode_png".into());
            let encoded = png(pixels)?;
            if encoded.len() > MAX_STICKER_BYTES {
                return Ok(None);
            }
            encoded
        }
    };
    Ok(Some(PreparedStickerImage {
        inspection: crate::inspect_image(&output)?,
        bytes: output,
        contact_sheet: preview.clone(),
        preview,
        duration_ms: 0,
        transformations,
    }))
}

#[cfg(test)]
mod tests {
    use crate::stickers::{png, prepare_image, StickerImageOptions};
    use image::{Rgba, RgbaImage};

    const ALPHA: [u8; 6] = [0, 1, 64, 127, 128, 255];
    /// Six vertical bands, one for each value in [`ALPHA`].
    fn bands(band: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(band * 6, height, |x, _| {
            Rgba([4, 7, 8, ALPHA[(x / band) as usize]])
        })
    }
    fn translucent() -> RgbaImage {
        bands(4, 12)
    }
    // Insert complete chunks (length, type, data and CRC) immediately after IHDR.
    fn png_with_chunks(chunks: &[&[u8]]) -> Vec<u8> {
        let mut bytes = png(translucent()).unwrap();
        bytes.splice(33..33, chunks.concat());
        bytes
    }
    fn prepare(bytes: &[u8], options: &StickerImageOptions) -> crate::PreparedStickerImage {
        prepare_image(bytes, options, true).unwrap()
    }

    #[test]
    fn png_with_only_pixels_and_color_hints_keeps_its_bytes() {
        let plain = png(translucent()).unwrap();
        let fit = StickerImageOptions {
            fit: true,
            ..Default::default()
        };
        // Written by hand with the sRGB values the PNG specification gives, and 96 dpi.
        let hinted = png_with_chunks(&[
            b"\x00\x00\x00\x20cHRM\x00\x00z\x26\x00\x00\x80\x84\x00\x00\xfa\x00\x00\x00\x80\xe8\x00\x00u\x30\x00\x00\xea\x60\x00\x00\x3a\x98\x00\x00\x17p\x9c\xbaQ\x3c",
            b"\x00\x00\x00\x04gAMA\x00\x00\xb1\x8f\x0b\xfca\x05",
            b"\x00\x00\x00\x01sRGB\x00\xae\xce\x1c\xe9",
            b"\x00\x00\x00\x09pHYs\x00\x00\x0e\xc4\x00\x00\x0e\xc4\x01\x95\x2b\x0e\x1b",
        ]);
        for (bytes, options) in [(plain, fit), (hinted, Default::default())] {
            let result = prepare(&bytes, &options);
            assert_eq!(result.bytes, bytes);
            assert_eq!(result.inspection.content_type, "image/png");
            assert!(result.transformations.is_empty());
        }
    }

    #[test]
    fn metadata_chunks_are_removed_without_touching_the_rest() {
        let bytes = png_with_chunks(&[
            b"\x00\x00\x00\x0etEXtAuthor\x00private\x3c\xbcSx",
            b"\x00\x00\x00\x07tIME\x07\xea\x0c\x0f\x0c\x00\x00\xef\x82\x96\x77",
        ]);
        let result = prepare(&bytes, &Default::default());
        assert_eq!(result.bytes, png(translucent()).unwrap());
        assert_eq!(result.transformations, ["strip_metadata"]);
    }

    #[test]
    fn trailer_and_resize_encode_a_new_png_with_every_alpha_value() {
        let mut trailed = png(translucent()).unwrap();
        trailed.extend_from_slice(b"private trailer");
        let result = prepare(&trailed, &Default::default());
        assert_eq!(result.transformations, ["encode_png"]);
        let decoded = image::load_from_memory(&result.bytes).unwrap().into_rgba8();
        assert_eq!(decoded, translucent());

        let options = StickerImageOptions {
            max_edge: Some(96),
            ..Default::default()
        };
        let result = prepare(&png(bands(32, 48)).unwrap(), &options);
        assert_eq!(result.inspection.content_type, "image/png");
        assert_eq!(result.transformations, ["resize_contain", "encode_png"]);
        let decoded = image::load_from_memory(&result.bytes).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (96, 24));
        // Sample the middle of each band, beyond the resampling filter's reach.
        for (band, alpha) in ALPHA.into_iter().enumerate() {
            assert_eq!(decoded[(band as u32 * 16 + 8, 12)][3], alpha);
        }
    }

    #[test]
    fn png_over_the_limit_becomes_a_gif_as_before() {
        let mut seed = 42u32;
        let noise = RgbaImage::from_fn(520, 520, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            Rgba(seed.to_le_bytes())
        });
        let bytes = png(noise).unwrap();
        assert!(bytes.len() > crate::MAX_STICKER_BYTES);
        let result = prepare(&bytes, &Default::default());
        assert_eq!(result.inspection.content_type, "image/gif");
        assert_eq!(result.transformations, ["encode_gif"]);
    }

    #[test]
    fn animated_png_is_refused_instead_of_flattened() {
        let mut bytes = png(RgbaImage::new(1, 1)).unwrap();
        // acTL (one frame) and fcTL (1x1, 100 ms) after IHDR, including CRCs.
        bytes.splice(
            33..33,
            [
                0, 0, 0, 8, 97, 99, 84, 76, 0, 0, 0, 1, 0, 0, 0, 0, 180, 45, 233, 160, 0, 0, 0, 26,
                102, 99, 84, 76, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
                0, 10, 0, 0, 90, 127, 48, 208,
            ],
        );
        let decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(&bytes)).unwrap();
        assert!(decoder.is_apng().unwrap());
        let error = prepare_image(&bytes, &Default::default(), true)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "sticker_input_unsupported");
    }
}
