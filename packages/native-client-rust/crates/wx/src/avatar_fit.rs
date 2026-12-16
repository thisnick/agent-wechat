//! Local avatar preparation. No account selection, daemon or network needed.
use super::*;
use image::{imageops, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgba, RgbaImage};
use std::io::{Cursor, Read};

const INPUT_BYTES: u64 = 32 * 1024 * 1024;

fn decode(file: &Path, data: &[u8]) -> Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    if reader.format().is_none()
        && file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("tga"))
    {
        reader.set_format(ImageFormat::Tga);
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    anyhow::ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 32_000_000,
        "invalid or oversized source"
    );
    let orientation = decoder.orientation()?;
    let mut source = DynamicImage::from_decoder(decoder)?;
    source.apply_orientation(orientation);
    Ok(source)
}

fn crop(w: u32, h: u32, fit: Option<&str>) -> Result<(u32, u32, u32, u32)> {
    let side = w.min(h);
    let dx = w - side;
    let dy = h - side;
    let (x, y, size) = match fit {
        None if w == h => (0, 0, side),
        None => bail!(
            "non-square image: choose --fit pad, center, top, bottom, left, right or X,Y,SIZE"
        ),
        Some("pad") => return Ok((0, 0, w, h)),
        Some("center") => (dx / 2, dy / 2, side),
        Some("top") if w <= h => (0, 0, side),
        Some("bottom") if w <= h => (0, dy, side),
        Some("left") if h <= w => (0, 0, side),
        Some("right") if h <= w => (dx, 0, side),
        Some(spec) => {
            let mut fields = spec.split(',');
            let mut value = || {
                fields
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .context("invalid --fit for this image")
            };
            let (x, y, size) = (value()?, value()?, value()?);
            anyhow::ensure!(
                fields.next().is_none()
                    && size > 0
                    && size <= side
                    && x <= w - size
                    && y <= h - size,
                "crop outside oriented source"
            );
            (x, y, size)
        }
    };
    Ok((x, y, size, size))
}

fn fit_image(
    file: &Path,
    data: &[u8],
    fit: Option<&str>,
    edge: u32,
    budget: usize,
) -> Result<Vec<u8>> {
    let source = decode(file, data)?;
    let (x, y, w, h) = crop(source.width(), source.height(), fit)?;
    let selected = source.crop_imm(x, y, w, h);
    let mut size = edge.min(w.max(h));
    loop {
        let scaled = selected
            .resize(size, size, imageops::FilterType::Lanczos3)
            .to_rgba8();
        let mut canvas = RgbaImage::from_pixel(size, size, Rgba([255; 4]));
        imageops::overlay(
            &mut canvas,
            &scaled,
            i64::from((size - scaled.width()) / 2),
            i64::from((size - scaled.height()) / 2),
        );
        let rgb = DynamicImage::ImageRgba8(canvas).into_rgb8();
        for quality in [95, 90, 85, 80, 75] {
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality)
                .encode_image(&rgb)?;
            if jpeg.len() <= budget {
                return Ok(jpeg);
            }
        }
        anyhow::ensure!(size > 64, "cannot fit image in the requested byte budget");
        size = (size * 7 / 8).max(64);
    }
}

pub(crate) fn for_upload(file: &Path, fit: Option<&str>, fast: bool) -> Result<Vec<u8>> {
    let data = private_input(file, INPUT_BYTES)?;
    let budget = if fast {
        256 * 1024
    } else {
        Core::MAX_OWN_AVATAR_BYTES
    };
    if fit.is_none()
        && data.len() <= budget
        && (!fast || data.starts_with(b"\xff\xd8"))
        && Core::valid_own_avatar(&data)
    {
        return Ok(data);
    }
    fit_image(file, &data, fit, 2560, budget)
}

pub(crate) fn preview(
    file: &Path,
    output: &Path,
    fit: Option<&str>,
    edge: u32,
    kib: u32,
) -> Result<Value> {
    anyhow::ensure!(
        (1..=2560).contains(&edge) && (1..=8192).contains(&kib),
        "invalid edge or max-kib"
    );
    let f = wechat_platform::OpenOptions::new()
        .read(true)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(file)?;
    anyhow::ensure!(f.metadata()?.is_file(), "input must be a regular file");
    let mut bytes = Vec::new();
    f.take(INPUT_BYTES + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= INPUT_BYTES, "source exceeds 32 MiB");
    let jpeg = fit_image(file, &bytes, fit, edge, kib as usize * 1024)?;
    let info = wechat_media::inspect_image(&jpeg)?;
    private_output(output, &jpeg)?;
    Ok(json!({"width":info.width, "height":info.height, "bytes":jpeg.len(), "format":"image/jpeg"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_crop_needs_an_explicit_choice() {
        assert!(crop(100, 200, None).is_err());
        assert_eq!(crop(100, 200, Some("top")).unwrap(), (0, 0, 100, 100));
        assert_eq!(crop(100, 200, Some("bottom")).unwrap(), (0, 100, 100, 100));
        assert_eq!(crop(200, 100, Some("right")).unwrap(), (100, 0, 100, 100));
        assert_eq!(crop(100, 200, Some("pad")).unwrap(), (0, 0, 100, 200));
        assert_eq!(crop(100, 200, Some("5,7,90")).unwrap(), (5, 7, 90, 90));
        for spec in [
            "5,7,100",
            "0,0,0",
            "-1,0,1",
            "right",
            "0,0,1,2",
            "0,0,4294967295",
        ] {
            assert!(crop(100, 200, Some(spec)).is_err());
        }
    }

    #[test]
    fn avatar_png_passthrough_and_fast_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("image.bin");
        let mut buf = Cursor::new(Vec::new());
        RgbaImage::new(96, 96)
            .write_to(&mut buf, ImageFormat::Png)
            .unwrap();
        private_output(&file, buf.get_ref()).unwrap();
        assert_eq!(for_upload(&file, None, false).unwrap(), buf.into_inner());
        let fast = for_upload(&file, None, true).unwrap();
        assert!(fast.len() <= 256 * 1024 && fast.starts_with(b"\xff\xd8"));
        assert!(Core::valid_own_avatar(&fast));
    }

    #[test]
    fn avatar_preview_is_local_private_and_upload_preserves_it() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source.png");
        let dst = dir.path().join("preview.jpg");
        RgbaImage::new(240, 120).save(&src).unwrap();
        assert!(preview(&src, &dst, None, 128, 4).is_err());
        assert!(!dst.exists());
        let info = preview(&src, &dst, Some("pad"), 128, 4).unwrap();
        assert_eq!(info["width"], 128);
        let data = for_upload(&dst, None, false).unwrap();
        assert_eq!(data, std::fs::read(&dst).unwrap());
        assert!(data.len() <= 4096);
        assert!(
            image::load_from_memory(&data)
                .unwrap()
                .to_rgb8()
                .get_pixel(64, 64)[0]
                > 245
        );
        assert!(preview(&src, &dst, Some("center"), 128, 4).is_err());
    }
}
