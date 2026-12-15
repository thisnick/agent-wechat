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
