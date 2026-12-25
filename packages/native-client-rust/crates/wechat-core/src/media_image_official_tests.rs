use super::*;

fn encode(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

/// Noise that PNG cannot compress, so any JPEG of it is much smaller.
fn noise(x: u32, y: u32) -> [u8; 3] {
    let mut n = x.wrapping_mul(0x9e37_79b9) ^ y.wrapping_mul(0x85eb_ca6b);
    n ^= n >> 15;
    n = n.wrapping_mul(0x2c1b_3c6d);
    n ^= n >> 12;
    let [r, g, b, _] = n.to_le_bytes();
    [r, g, b]
}

/// A disc of photo-like pixels on a fully transparent square, like a cut-out.
fn transparent_disc(edge: u32) -> DynamicImage {
    let centre = f64::from(edge) / 2.0;
    DynamicImage::ImageRgba8(image::RgbaImage::from_fn(edge, edge, |x, y| {
        let distance = (f64::from(x) - centre).hypot(f64::from(y) - centre);
        if distance < centre * 0.6 {
            let [r, g, b] = noise(x, y);
            image::Rgba([r, g, b, 255])
        } else {
            image::Rgba([0, 0, 0, 0])
        }
    }))
}

fn photo_like(width: u32, height: u32) -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, y| {
        image::Rgb(noise(x, y))
    }))
}

fn decode(bytes: &[u8]) -> DynamicImage {
    image::load_from_memory(bytes).unwrap()
}

fn corner(bytes: &[u8]) -> [u8; 3] {
    decode(bytes).to_rgb8().get_pixel(0, 0).0
}

#[test]
fn transparent_png_copies_fill_with_white_and_keep_the_png_original() {
    let png = encode(&transparent_disc(1200), ImageFormat::Png);
    let copies = official_image_copies(&png, None, None, true).unwrap();
    assert_eq!(copies.original.as_deref(), Some(png.as_slice()));
    assert_eq!(
        image::guess_format(&copies.standard).unwrap(),
        ImageFormat::Jpeg
    );
    for copy in [&copies.standard, &copies.thumbnail] {
        assert!(corner(copy).iter().all(|&c| c >= 250), "{:?}", corner(copy));
    }
    assert_eq!(decode(&copies.standard).width(), 1080);
    assert_eq!(decode(&copies.thumbnail).width(), 180);
}

#[test]
fn standard_sends_have_no_original() {
    let png = encode(&transparent_disc(400), ImageFormat::Png);
    assert!(official_image_copies(&png, None, None, false)
        .unwrap()
        .original
        .is_none());
}

fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle)
}

/// `png` with a text chunk holding `text` before its end chunk.
fn with_png_text(png: &[u8], text: &[u8]) -> Vec<u8> {
    let body = [b"tEXt".as_slice(), b"Comment\0", text].concat();
    let mut chunk = ((body.len() - 4) as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(&body);
    chunk.extend_from_slice(&crc32fast::hash(&body).to_be_bytes());
    let end = png.len() - 12;
    [&png[..end], &chunk, &png[end..]].concat()
}

/// `jpeg` with a comment segment holding `text` after its start marker.
fn with_jpeg_comment(jpeg: &[u8], text: &[u8]) -> Vec<u8> {
    let mut segment = vec![0xff, 0xfe];
    segment.extend(((text.len() + 2) as u16).to_be_bytes());
    segment.extend_from_slice(text);
    [&jpeg[..2], &segment, &jpeg[2..]].concat()
}

/// `jpeg` with an Exif segment whose only entry is Orientation = 6 (rotate 90 degrees).
fn rotated(mut jpeg: Vec<u8>) -> Vec<u8> {
    let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
    exif.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
    let mut segment = vec![0xff, 0xe1];
    segment.extend(((exif.len() + 2) as u16).to_be_bytes());
    segment.extend(exif);
    jpeg.splice(2..2, segment);
    jpeg
}

fn dimensions(bytes: &[u8]) -> (u32, u32) {
    let image = decode(bytes);
    (image.width(), image.height())
}

#[test]
fn a_png_that_jpeg_cannot_shrink_by_a_tenth_stays_a_png_without_its_metadata() {
    // A flat 64 px PNG is a few hundred bytes; any JPEG of it is larger.
    let flat = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        64,
        image::Rgba([10, 120, 200, 128]),
    ));
    let png = with_png_text(&encode(&flat, ImageFormat::Png), b"private note");
    assert!(contains(&png, b"private note"));
    let copies = official_image_copies(&png, None, None, true).unwrap();
    assert_eq!(copies.original.as_deref(), Some(png.as_slice()));
    assert_eq!(
        image::guess_format(&copies.standard).unwrap(),
        ImageFormat::Png
    );
    assert!(!contains(&copies.standard, b"private note"));
    assert_eq!(decode(&copies.standard).to_rgba8(), flat.to_rgba8());
    // A photo-like PNG compresses well, so it is re-encoded.
    let photo = encode(&photo_like(600, 400), ImageFormat::Png);
    let copies = official_image_copies(&photo, None, None, false).unwrap();
    assert_eq!(
        image::guess_format(&copies.standard).unwrap(),
        ImageFormat::Jpeg
    );
    assert_eq!(dimensions(&copies.standard), (600, 400));
    // A PNG that must be resized is always re-encoded as a JPEG.
    let big = encode(
        &DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2000,
            1500,
            image::Rgba([10, 120, 200, 128]),
        )),
        ImageFormat::Png,
    );
    let copies = official_image_copies(&big, None, None, false).unwrap();
    assert_eq!(
        image::guess_format(&copies.standard).unwrap(),
        ImageFormat::Jpeg
    );
    assert_eq!(dimensions(&copies.standard), (1440, 1080));
}

#[test]
fn a_jpeg_source_is_never_kept_as_the_standard_copy() {
    let flat = DynamicImage::ImageRgb8(RgbImage::from_pixel(64, 64, image::Rgb([10, 120, 200])));
    let jpeg = with_jpeg_comment(&encode(&flat, ImageFormat::Jpeg), b"private note");
    let copies = official_image_copies(&jpeg, None, None, true).unwrap();
    assert_eq!(copies.original.as_deref(), Some(jpeg.as_slice()));
    assert_ne!(copies.standard, jpeg);
    assert!(!contains(&copies.standard, b"private note"));
    assert_eq!(dimensions(&copies.standard), (64, 64));
}

#[test]
fn rotated_sources_make_upright_copies_that_the_upload_accepts() {
    use wechat_protocol::media::{PreparedImageUpload, PreparedStandardImageUpload};
    let source = rotated(encode(&photo_like(200, 100), ImageFormat::Jpeg));
    let copies = official_image_copies(&source, None, None, true).unwrap();
    let (original, standard, thumbnail) = copies.parts();
    assert_eq!(original, source);
    assert_eq!(dimensions(&standard), (100, 200));
    assert_eq!(dimensions(&thumbnail), (90, 180));
    PreparedImageUpload::prepare(&original, &standard, &thumbnail, "a.jpg", "filehelper").unwrap();
    PreparedStandardImageUpload::prepare(&standard, &thumbnail, "a.jpg", "filehelper").unwrap();
}

#[test]
fn a_supplied_standard_copy_without_a_thumbnail_is_previewed_from_that_copy() {
    use wechat_protocol::media::PreparedStandardImageUpload;
    let source = encode(&photo_like(1200, 800), ImageFormat::Png);
    // A small rotated JPEG supplied as the standard copy.
    let supplied = rotated(encode(&photo_like(120, 60), ImageFormat::Jpeg));
    let copies = official_image_copies(&source, Some(supplied.clone()), None, false).unwrap();
    assert_eq!(copies.standard, supplied);
    assert_eq!(dimensions(&copies.thumbnail), (60, 120));
    PreparedStandardImageUpload::prepare(
        &copies.standard,
        &copies.thumbnail,
        "a.png",
        "filehelper",
    )
    .unwrap();
}

#[test]
fn other_formats_become_jpeg_originals_on_white() {
    let bmp = encode(&transparent_disc(64), ImageFormat::Bmp);
    let original = official_image_copies(&bmp, None, None, true)
        .unwrap()
        .original
        .unwrap();
    assert_eq!(image::guess_format(&original).unwrap(), ImageFormat::Jpeg);
    assert!(corner(&original).iter().all(|&c| c >= 250));
}

#[test]
fn standard_dimensions_cap_the_short_edge_and_pixel_count_without_enlarging() {
    assert_eq!(standard_dimensions(4000, 3000), (1440, 1080));
    assert_eq!(standard_dimensions(3000, 4000), (1080, 1440));
    assert_eq!(standard_dimensions(800, 600), (800, 600));
    // 20,000 x 1,000 keeps its short edge but holds 20 MP, so both edges shrink.
    let (w, h) = standard_dimensions(20_000, 1_000);
    assert!(u64::from(w) * u64::from(h) <= STANDARD_MAX_PIXELS);
    assert_eq!((w, h), (14_310, 715));
}

#[test]
fn thumbnails_fit_in_180_px_and_crop_long_images_to_16_by_9() {
    assert_eq!(thumbnail_crop(1000, 800), (0, 0, 1000, 800));
    assert_eq!(fit_inside(1000, 800, 180), (180, 144));
    assert_eq!(fit_inside(120, 90, 180), (120, 90));
    // 4:1 is longer than 2.2:1, so the centre 16:9 is kept.
    assert_eq!(thumbnail_crop(2000, 500), (556, 0, 888, 500));
    assert_eq!(thumbnail_crop(500, 2000), (0, 556, 500, 888));
    assert_eq!(fit_inside(888, 500, 180), (180, 101));
    let png = encode(&photo_like(2000, 500), ImageFormat::Png);
    let thumbnail = decode(
        &official_image_copies(&png, None, None, false)
            .unwrap()
            .thumbnail,
    );
    assert_eq!((thumbnail.width(), thumbnail.height()), (180, 101));
}

#[test]
fn on_white_blends_partial_alpha() {
    let pixel = |rgba: [u8; 4]| {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(1, 1, image::Rgba(rgba)));
        on_white(&image).get_pixel(0, 0).0
    };
    assert_eq!(pixel([0, 0, 0, 0]), [255, 255, 255]);
    assert_eq!(pixel([0, 0, 0, 255]), [0, 0, 0]);
    assert_eq!(pixel([0, 0, 0, 128]), [127, 127, 127]);
    assert_eq!(pixel([200, 100, 0, 255]), [200, 100, 0]);
}

/// Insert an arbitrary PNG chunk before `IEND`.
fn with_png_chunk(png: &[u8], kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let body = [kind.as_slice(), data].concat();
    let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(&body);
    chunk.extend_from_slice(&crc32fast::hash(&body).to_be_bytes());
    let end = png.len() - 12;
    [&png[..end], &chunk, &png[end..]].concat()
}

#[test]
fn external_palette_png_is_not_replaced_by_a_larger_jpeg_and_strips_metadata() {
    // Generated externally with Pillow (822x109 8-bit indexed color type 3 with PLTE).
    let palette_png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    assert_eq!(palette_png[25], 3, "fixture must be indexed palette PNG");
    let flat = on_white(&decode(palette_png));
    let jpeg = encode_jpeg(&flat, STANDARD_QUALITY).unwrap();
    let reencoded = clean_png(decode(palette_png)).unwrap();
    // Confirm the fixture triggers the exact bug: JPEG is larger than the source palette PNG,
    // yet >10% smaller than the 24-bit RGB re-encode from `clean_png`.
    assert!(jpeg.len() > palette_png.len());
    assert!(reencoded.len().saturating_sub(jpeg.len()) * 100 >= 10 * reencoded.len());

    // Without metadata: standard copy stays PNG and is smaller than the lossy JPEG.
    let copies = official_image_copies(palette_png, None, None, false).unwrap();
    assert!(copies.original.is_none());
    assert_eq!(
        image::guess_format(&copies.standard).unwrap(),
        ImageFormat::Png,
        "small palette PNG ({} B) must not be replaced by a larger JPEG ({} B)",
        palette_png.len(),
        jpeg.len()
    );
    assert!(copies.standard.len() <= palette_png.len());
    assert!(copies.standard.len() < jpeg.len());
    assert_eq!(
        decode(&copies.standard).to_rgba8(),
        decode(palette_png).to_rgba8()
    );

    // With metadata chunks and trailing bytes: metadata is removed, original keeps source bytes,
    // and standard copy stays a compact PNG without any metadata.
    let mut with_meta = with_png_text(palette_png, b"secret-comment");
    with_meta = with_png_chunk(&with_meta, b"tIME", &[0x07, 0xea, 12, 25, 8, 0, 0]);
    with_meta = with_png_chunk(
        &with_meta,
        b"iTXt",
        b"Author\0\0\0\0\0secret-author-profile",
    );
    with_meta.extend_from_slice(b"trailing-secret-bytes");
    assert!(contains(&with_meta, b"secret-comment"));
    assert!(contains(&with_meta, b"secret-author-profile"));
    assert!(contains(&with_meta, b"trailing-secret-bytes"));

    let copies_with_meta = official_image_copies(&with_meta, None, None, true).unwrap();
    assert_eq!(
        copies_with_meta.original.as_deref(),
        Some(with_meta.as_slice())
    );
    assert_eq!(
        image::guess_format(&copies_with_meta.standard).unwrap(),
        ImageFormat::Png
    );
    assert_ne!(copies_with_meta.standard, with_meta);
    assert!(!contains(&copies_with_meta.standard, b"secret-comment"));
    assert!(!contains(
        &copies_with_meta.standard,
        b"secret-author-profile"
    ));
    assert!(!contains(
        &copies_with_meta.standard,
        b"trailing-secret-bytes"
    ));
    assert!(copies_with_meta.standard.len() <= palette_png.len());
    assert_eq!(
        decode(&copies_with_meta.standard).to_rgba8(),
        decode(palette_png).to_rgba8()
    );

    // Transparent indexed palette PNG (PLTE + tRNS) generated externally with Pillow keeps
    // its alpha in the PNG standard copy, removes metadata, and fills white in the thumbnail.
    let alpha_png = include_bytes!("../tests/fixtures/send-images/palette-alpha.png");
    assert_eq!(
        alpha_png[25], 3,
        "alpha fixture must be indexed palette PNG"
    );
    let alpha_with_meta = with_png_text(alpha_png, b"alpha-secret");
    let alpha_copies = official_image_copies(&alpha_with_meta, None, None, false).unwrap();
    assert_eq!(
        image::guess_format(&alpha_copies.standard).unwrap(),
        ImageFormat::Png
    );
    assert!(!contains(&alpha_copies.standard, b"alpha-secret"));
    assert!(alpha_copies.standard.len() <= alpha_png.len());
    assert_eq!(
        decode(&alpha_copies.standard).to_rgba8(),
        decode(alpha_png).to_rgba8()
    );
    assert!(corner(&alpha_copies.thumbnail).iter().all(|&c| c >= 250));
}

/// Insert an arbitrary PNG chunk immediately after `IHDR` (before `PLTE`/`IDAT`).
fn with_png_chunk_before_idat(png: &[u8], kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let body = [kind.as_slice(), data].concat();
    let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(&body);
    chunk.extend_from_slice(&crc32fast::hash(&body).to_be_bytes());
    let after_ihdr = 8 + 25;
    [&png[..after_ihdr], &chunk, &png[after_ihdr..]].concat()
}

/// Raw TIFF payload (little-endian) whose only tag is Orientation = `orientation`.
fn exif_orientation_tiff(orientation: u16) -> Vec<u8> {
    let mut tiff = b"II*\0\x08\0\0\0\x01\0".to_vec();
    tiff.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0]);
    tiff.extend(orientation.to_le_bytes());
    tiff.extend([0, 0, 0, 0, 0, 0]);
    tiff
}

#[test]
fn png_metadata_stripping_handles_orientation_16bit_oversized_and_malformed_inputs() {
    let palette_png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");

    // 1. Upright eXIf (Orientation = 1) on a palette PNG still takes the lossless strip path.
    let upright_exif = with_png_chunk_before_idat(palette_png, b"eXIf", &exif_orientation_tiff(1));
    assert_eq!(source_orientation(&upright_exif), Orientation::NoTransforms);
    assert!(contains(&upright_exif, b"eXIf"));
    let upright_copies = official_image_copies(&upright_exif, None, None, false).unwrap();
    assert_eq!(
        image::guess_format(&upright_copies.standard).unwrap(),
        ImageFormat::Png
    );
    assert!(!contains(&upright_copies.standard, b"eXIf"));
    assert!(upright_copies.standard.len() <= palette_png.len());

    // 2. Rotated PNG (eXIf Orientation = 6) falls back to re-encoding upright with no eXIf.
    let flat_rect =
        DynamicImage::ImageRgb8(RgbImage::from_pixel(120, 60, image::Rgb([10, 90, 200])));
    let rotated_png = with_png_chunk_before_idat(
        &encode(&flat_rect, ImageFormat::Png),
        b"eXIf",
        &exif_orientation_tiff(6),
    );
    assert_eq!(source_orientation(&rotated_png), Orientation::Rotate90);
    let rotated_copies = official_image_copies(&rotated_png, None, None, true).unwrap();
    assert_eq!(
        rotated_copies.original.as_deref(),
        Some(rotated_png.as_slice())
    );
    assert_eq!(
        image::guess_format(&rotated_copies.standard).unwrap(),
        ImageFormat::Png
    );
    assert!(!contains(&rotated_copies.standard, b"eXIf"));
    assert_eq!(dimensions(&rotated_copies.standard), (60, 120));
    assert_eq!(dimensions(&rotated_copies.thumbnail), (60, 120));

    // 3. A small palette PNG carrying > KEEP_PNG_MAX_BYTES of metadata strips metadata and stays PNG.
    let huge_text = vec![b'x'; KEEP_PNG_MAX_BYTES + 4096];
    let bloated_png = with_png_text(palette_png, &huge_text);
    assert!(bloated_png.len() > KEEP_PNG_MAX_BYTES);
    let bloated_copies = official_image_copies(&bloated_png, None, None, false).unwrap();
    assert_eq!(
        image::guess_format(&bloated_copies.standard).unwrap(),
        ImageFormat::Png
    );
    assert!(bloated_copies.standard.len() <= palette_png.len());
    assert!(!contains(&bloated_copies.standard, b"Comment"));

    // 4. Optional PLTE on a truecolor RGB PNG (color type 2) is dropped by metadata stripping.
    let flat_rgb = encode(
        &DynamicImage::ImageRgb8(RgbImage::from_pixel(64, 64, image::Rgb([30, 60, 90]))),
        ImageFormat::Png,
    );
    // Insert optional PLTE immediately after IHDR (byte offset 8 + 25 = 33).
    let plte_body = [b"PLTE".as_slice(), b"SECRET"].concat();
    let mut plte_chunk = 6u32.to_be_bytes().to_vec();
    plte_chunk.extend_from_slice(&plte_body);
    plte_chunk.extend_from_slice(&crc32fast::hash(&plte_body).to_be_bytes());
    let rgb_with_plte = [&flat_rgb[..33], &plte_chunk, &flat_rgb[33..]].concat();
    assert!(contains(&rgb_with_plte, b"SECRET"));
    let stripped_rgb = match strip_png_metadata(&rgb_with_plte) {
        StrippedPng::Clean(out) => out,
        _ => panic!("expected clean strip for truecolor RGB PNG with optional PLTE"),
    };
    assert!(!contains(&stripped_rgb, b"PLTE"));
    assert!(!contains(&stripped_rgb, b"SECRET"));
    assert_eq!(decode(&stripped_rgb).to_rgb8(), decode(&flat_rgb).to_rgb8());

    // 5. 16-bit PNG falls back to 8-bit `clean_png` without metadata.
    let img16 = DynamicImage::ImageRgb16(image::ImageBuffer::from_pixel(
        64,
        64,
        image::Rgb([1000, 20_000, 50_000]),
    ));
    let png16 = with_png_text(&encode(&img16, ImageFormat::Png), b"meta16");
    assert!(matches!(strip_png_metadata(&png16), StrippedPng::Fallback));
    let copies16 = official_image_copies(&png16, None, None, false).unwrap();
    assert_eq!(
        image::guess_format(&copies16.standard).unwrap(),
        ImageFormat::Png
    );
    assert_eq!(
        copies16.standard[24], 8,
        "fallback must normalize to 8-bit PNG"
    );
    assert!(!contains(&copies16.standard, b"meta16"));

    // 6. Malformed CRC, unknown critical chunk, and oversized IDAT fail safe.
    let mut bad_crc = palette_png.to_vec();
    let last_byte = bad_crc.len() - 1;
    bad_crc[last_byte] ^= 0xff;
    assert!(matches!(
        strip_png_metadata(&bad_crc),
        StrippedPng::Fallback
    ));

    let unknown_critical = with_png_chunk(palette_png, b"CrIt", b"payload");
    assert!(matches!(
        strip_png_metadata(&unknown_critical),
        StrippedPng::Fallback
    ));

    // A PNG whose kept IDAT alone exceeds KEEP_PNG_MAX_BYTES triggers TooLarge immediately.
    let big_idat = with_png_chunk(&flat_rgb, b"IDAT", &vec![0u8; KEEP_PNG_MAX_BYTES]);
    assert!(matches!(
        strip_png_metadata(&big_idat),
        StrippedPng::TooLarge
    ));
}

#[test]
fn legacy_official_sizing_keeps_pre_upgrade_bytes_while_strip_png_preserves_palette_png() {
    use crate::media::{image_variants, ImageVariantSizing};
    use crate::media_types::ImageSendQuality;

    let palette_png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let legacy = image_variants(
        palette_png,
        None,
        None,
        ImageVariantSizing::Official,
        ImageSendQuality::Standard,
    )
    .unwrap();
    assert_eq!(
        image::guess_format(&legacy.standard).unwrap(),
        ImageFormat::Jpeg,
        "ImageVariantSizing::Official must reproduce pre-upgrade bytes for in-flight jobs"
    );

    let updated = image_variants(
        palette_png,
        None,
        None,
        ImageVariantSizing::OfficialStripPng,
        ImageSendQuality::Standard,
    )
    .unwrap();
    assert_eq!(
        image::guess_format(&updated.standard).unwrap(),
        ImageFormat::Png,
        "ImageVariantSizing::OfficialStripPng must keep the compact palette PNG"
    );
    assert!(updated.standard.len() <= palette_png.len());
    assert!(updated.standard.len() < legacy.standard.len());
}

/// Build a valid PNG with uncompressed (zlib level 0) `IDAT`, simulating a weakly compressed PNG.
fn uncompressed_png(width: u32, height: u32, color_type: u8, pixel: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let push_chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc32fast::hash(&out[start..]).to_be_bytes());
    };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, color_type, 0, 0, 0]);

    let mut row = Vec::with_capacity(1 + (width as usize) * pixel.len());
    row.push(0); // filter type None
    for _ in 0..width {
        row.extend_from_slice(pixel);
    }
    let mut scanlines = Vec::with_capacity(row.len() * (height as usize));
    for _ in 0..height {
        scanlines.extend_from_slice(&row);
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
    z.write_all(&scanlines).unwrap();
    let idat = z.finish().unwrap();

    let mut out = PNG_SIGNATURE.to_vec();
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &idat);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn weakly_compressed_flat_rgb_and_transparent_pngs_fall_through_to_clean_png_without_growing() {
    // 1. Weakly compressed flat 800x600 RGB PNG (~1.44 MB): stripped copy loses to JPEG, so
    // standard_copy falls through to clean_png and keeps a tiny lossless PNG without metadata.
    let weak_rgb = with_png_text(
        &uncompressed_png(800, 600, 2, &[10, 120, 200]),
        b"weak-rgb-secret",
    );
    assert!(weak_rgb.len() > 1_400_000 && weak_rgb.len() <= KEEP_PNG_MAX_BYTES);
    let rgb_jpeg = encode_jpeg(&on_white(&decode(&weak_rgb)), STANDARD_QUALITY).unwrap();
    assert!(
        weak_rgb.len().saturating_sub(rgb_jpeg.len()) * 100 >= 10 * weak_rgb.len(),
        "JPEG must save >= 10% over the weakly compressed RGB source"
    );
    let rgb_copies = official_image_copies(&weak_rgb, None, None, false).unwrap();
    assert_eq!(
        image::guess_format(&rgb_copies.standard).unwrap(),
        ImageFormat::Png
    );
    assert!(rgb_copies.standard.len() <= weak_rgb.len());
    assert!(rgb_copies.standard.len() < rgb_jpeg.len());
    assert!(!contains(&rgb_copies.standard, b"weak-rgb-secret"));
    assert_eq!(
        decode(&rgb_copies.standard).to_rgb8(),
        decode(&weak_rgb).to_rgb8()
    );

    // 2. Weakly compressed flat 800x600 RGBA PNG with transparency (~1.92 MB): falls through to
    // clean_png, preserving transparency instead of flattening onto white in a JPEG.
    let weak_rgba = with_png_text(
        &uncompressed_png(800, 600, 6, &[10, 120, 200, 128]),
        b"weak-rgba-secret",
    );
    assert!(weak_rgba.len() > 1_900_000 && weak_rgba.len() <= KEEP_PNG_MAX_BYTES);
    let rgba_jpeg = encode_jpeg(&on_white(&decode(&weak_rgba)), STANDARD_QUALITY).unwrap();
    assert!(weak_rgba.len().saturating_sub(rgba_jpeg.len()) * 100 >= 10 * weak_rgba.len());
    let rgba_copies = official_image_copies(&weak_rgba, None, None, false).unwrap();
    assert_eq!(
        image::guess_format(&rgba_copies.standard).unwrap(),
        ImageFormat::Png
    );
    assert!(rgba_copies.standard.len() <= weak_rgba.len());
    assert!(rgba_copies.standard.len() < rgba_jpeg.len());
    assert!(!contains(&rgba_copies.standard, b"weak-rgba-secret"));
    assert_eq!(
        decode(&rgba_copies.standard).to_rgba8(),
        decode(&weak_rgba).to_rgba8()
    );
    let thumb_corner = corner(&rgba_copies.thumbnail);
    let expected_on_white = [132u8, 187, 227];
    assert!(
        thumb_corner
            .iter()
            .zip(expected_on_white)
            .all(|(&got, want)| got.abs_diff(want) <= 5),
        "thumbnail should blend semi-transparent RGBA onto white: got {thumb_corner:?}, expected ~{expected_on_white:?}"
    );

    // 3. Re-encoding a compact palette PNG can never produce a standard copy larger than source.
    let palette_png = include_bytes!("../tests/fixtures/send-images/palette-banner.png");
    let palette_copies = official_image_copies(palette_png, None, None, false).unwrap();
    assert!(palette_copies.standard.len() <= palette_png.len());
}
