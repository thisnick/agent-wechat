//! QR code images the daemon returns or draws itself.

use crate::own_profile_types::OwnQrCodeStyle;
use image::{ImageReader, Limits};
use std::io::Cursor;

/// Default gradient endpoints for colorful personal QR codes (WeChat green to
/// cyan-blue from the official mobile client's preset palette).
const DEFAULT_COLORFUL_GRADIENT: ([u8; 3], [u8; 3]) = ([0x00, 0xA3, 0x61], [0x23, 0x94, 0xC5]);

/// One invite QR code, as an image to show.
#[derive(Debug)]
pub struct GroupQrImage {
    /// WeChat's own image, or a PNG drawn from `url` when WeChat sent only the
    /// text.
    pub bytes: Vec<u8>,
    /// `image/png`, `image/jpeg` or `image/gif`, from the image's own header.
    pub media_type: &'static str,
    /// The text the code holds, when WeChat sent it.
    pub url: Option<String>,
}

/// Draw `text` as a black-on-white QR code PNG with a four-module border.
pub fn qr_png(text: &str) -> anyhow::Result<Vec<u8>> {
    render_qr_png(
        text,
        wechat_error::codes::GROUP_QR_CODE_UNAVAILABLE,
        |_, _, _| [0, 0, 0],
    )
}

/// Draw a personal QR code PNG for `text` in either classic black-on-white or a
/// colorful diagonal foreground gradient on white, optionally deriving gradient
/// colors from the account's cached avatar bytes.
pub(crate) fn own_qr_png(
    text: &str,
    style: OwnQrCodeStyle,
    avatar_bytes: Option<&[u8]>,
) -> anyhow::Result<Vec<u8>> {
    match style {
        OwnQrCodeStyle::Classic => render_qr_png(
            text,
            wechat_error::codes::OWN_QR_CODE_UNAVAILABLE,
            |_, _, _| [0, 0, 0],
        ),
        OwnQrCodeStyle::Colorful => {
            let (start, end) = avatar_bytes
                .and_then(extract_avatar_gradient)
                .unwrap_or(DEFAULT_COLORFUL_GRADIENT);
            render_qr_png(
                text,
                wechat_error::codes::OWN_QR_CODE_UNAVAILABLE,
                |x, y, size| interpolate_diagonal(start, end, x, y, size),
            )
        }
    }
}

fn render_qr_png(
    text: &str,
    error_code: wechat_error::ErrorCode,
    dark_rgb: impl Fn(u32, u32, u32) -> [u8; 3],
) -> anyhow::Result<Vec<u8>> {
    let qr = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium)
        .map_err(|_| anyhow::anyhow!(error_code))?;
    let scale = 6;
    let border = 4;
    let size = (qr.size() + border * 2) as u32 * scale;
    let image = image::RgbImage::from_fn(size, size, |x, y| {
        let dark = qr.get_module(
            x as i32 / scale as i32 - border,
            y as i32 / scale as i32 - border,
        );
        image::Rgb(if dark {
            dark_rgb(x, y, size)
        } else {
            [255, 255, 255]
        })
    });
    let mut bytes = Cursor::new(vec![]);
    image.write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

fn interpolate_diagonal(start: [u8; 3], end: [u8; 3], x: u32, y: u32, size: u32) -> [u8; 3] {
    let span = size.saturating_sub(1).max(1) as f32;
    let t = (x as f32 + (span - y as f32)) / (2.0 * span);
    let mix = |a: u8, b: u8| -> u8 {
        ((a as f32) + ((b as f32) - (a as f32)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [
        mix(start[0], end[0]),
        mix(start[1], end[1]),
        mix(start[2], end[2]),
    ]
}

fn extract_avatar_gradient(bytes: &[u8]) -> Option<([u8; 3], [u8; 3])> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }

    const BUCKETS: usize = 12;
    let mut buckets = [(0.0f32, 0.0f32, 0.0f32, 0.0f32, 0u32); BUCKETS];
    let step_x = (w / 40).max(1);
    let step_y = (h / 40).max(1);
    for y in (0..h).step_by(step_y as usize) {
        for x in (0..w).step_by(step_x as usize) {
            let [r, g, b, a] = rgba.get_pixel(x, y).0;
            if a < 200 {
                continue;
            }
            let (hue, sat, val) = rgb_to_hsv(r, g, b);
            if sat < 0.25 || val < 0.15 {
                continue;
            }
            let idx = ((hue / 30.0).floor() as usize) % BUCKETS;
            let weight = sat * sat;
            let entry = &mut buckets[idx];
            entry.0 += weight;
            entry.1 += f32::from(r) * weight;
            entry.2 += f32::from(g) * weight;
            entry.3 += f32::from(b) * weight;
            entry.4 += 1;
        }
    }

    let (primary_idx, primary) = buckets
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.4 >= 4 && entry.0 > 0.0)
        .max_by(|a, b| a.1 .0.total_cmp(&b.1 .0))?;
    let c1 = clamp_qr_contrast(bucket_avg(*primary));

    let secondary = buckets
        .iter()
        .enumerate()
        .filter(|(idx, entry)| {
            let dist = idx.abs_diff(primary_idx);
            let circular = dist.min(BUCKETS - dist);
            circular >= 2 && entry.4 >= 4 && entry.0 >= primary.0 * 0.25
        })
        .max_by(|a, b| a.1 .0.total_cmp(&b.1 .0))
        .map(|(_, entry)| clamp_qr_contrast(bucket_avg(*entry)));

    let c2 = secondary.unwrap_or_else(|| shift_hue_and_clamp(c1, 40.0));
    Some((c1, c2))
}

fn bucket_avg(entry: (f32, f32, f32, f32, u32)) -> [u8; 3] {
    [
        (entry.1 / entry.0).round().clamp(0.0, 255.0) as u8,
        (entry.2 / entry.0).round().clamp(0.0, 255.0) as u8,
        (entry.3 / entry.0).round().clamp(0.0, 255.0) as u8,
    ]
}

fn clamp_qr_contrast(rgb: [u8; 3]) -> [u8; 3] {
    let (h, s, v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
    let sat = s.clamp(0.45, 0.92);
    let mut val = v.clamp(0.28, 0.78);
    let mut out = hsv_to_rgb(h, sat, val);
    let luma = perceived_luma(out);
    if luma > 138.0 {
        val *= 138.0 / luma;
        out = hsv_to_rgb(h, sat, val.max(0.22));
    }
    out
}

fn shift_hue_and_clamp(rgb: [u8; 3], delta_deg: f32) -> [u8; 3] {
    let (h, s, v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
    let shifted = hsv_to_rgb((h + delta_deg).rem_euclid(360.0), s, v);
    clamp_qr_contrast(shifted)
}

fn perceived_luma([r, g, b]: [u8; 3]) -> f32 {
    0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r) / 255.0;
    let gf = f32::from(g) / 255.0;
    let bf = f32::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let hue = if delta <= f32::EPSILON {
        0.0
    } else if (max - rf).abs() <= f32::EPSILON {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() <= f32::EPSILON {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    let sat = if max <= f32::EPSILON {
        0.0
    } else {
        delta / max
    };
    (hue, sat, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match (h / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to_u8 = |ch: f32| ((ch + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [to_u8(r1), to_u8(g1), to_u8(b1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_rgb(bytes: &[u8]) -> image::RgbImage {
        image::load_from_memory(bytes).unwrap().to_rgb8()
    }

    #[test]
    fn classic_qr_is_strictly_black_and_white() {
        let png = own_qr_png("https://u.wechat.com/test", OwnQrCodeStyle::Classic, None).unwrap();
        let img = decode_rgb(&png);
        let mut saw_black = false;
        let mut saw_white = false;
        for pixel in img.pixels() {
            match pixel.0 {
                [0, 0, 0] => saw_black = true,
                [255, 255, 255] => saw_white = true,
                other => panic!("unexpected non-monochrome pixel in classic QR: {other:?}"),
            }
        }
        assert!(saw_black && saw_white);
    }

    #[test]
    fn colorful_qr_renders_saturated_high_contrast_gradient_on_white() {
        let png = own_qr_png("https://u.wechat.com/test", OwnQrCodeStyle::Colorful, None).unwrap();
        let img = decode_rgb(&png);
        let mut colored = std::collections::BTreeSet::new();
        for pixel in img.pixels() {
            if pixel.0 == [255, 255, 255] {
                continue;
            }
            assert!(
                pixel.0[0] != pixel.0[1] || pixel.0[1] != pixel.0[2],
                "expected colored foreground pixel, got grayscale {:?}",
                pixel.0
            );
            assert!(
                perceived_luma(pixel.0) <= 150.0,
                "foreground pixel {:?} is too light for reliable QR scanning",
                pixel.0
            );
            colored.insert(pixel.0);
        }
        assert!(
            colored.len() > 8,
            "expected smooth gradient across QR modules, saw only {} distinct colors",
            colored.len()
        );
    }

    #[test]
    fn colorful_qr_adapts_to_avatar_colors_and_falls_back_on_grayscale_avatar() {
        let red_blue = image::RgbImage::from_fn(40, 40, |x, _| {
            if x < 20 {
                image::Rgb([220, 40, 40])
            } else {
                image::Rgb([40, 80, 220])
            }
        });
        let mut red_blue_png = Cursor::new(Vec::new());
        red_blue
            .write_to(&mut red_blue_png, image::ImageFormat::Png)
            .unwrap();
        let (c1, c2) = extract_avatar_gradient(&red_blue_png.into_inner()).unwrap();
        assert_ne!(c1, c2);
        assert!(perceived_luma(c1) <= 140.0);
        assert!(perceived_luma(c2) <= 140.0);

        // Full-channel vibrant colors (HSV value == 1.0) must still be extracted and clamped.
        let bright = image::RgbImage::from_fn(40, 40, |x, _| {
            if x < 20 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 136, 255])
            }
        });
        let mut bright_png = Cursor::new(Vec::new());
        bright
            .write_to(&mut bright_png, image::ImageFormat::Png)
            .unwrap();
        let (b1, b2) = extract_avatar_gradient(&bright_png.into_inner()).unwrap();
        assert_ne!(b1, b2);
        assert!(perceived_luma(b1) <= 140.0);
        assert!(perceived_luma(b2) <= 140.0);

        let gray = image::RgbImage::from_pixel(32, 32, image::Rgb([128, 128, 128]));
        let mut gray_png = Cursor::new(Vec::new());
        gray.write_to(&mut gray_png, image::ImageFormat::Png)
            .unwrap();
        assert!(extract_avatar_gradient(&gray_png.into_inner()).is_none());
    }
}
