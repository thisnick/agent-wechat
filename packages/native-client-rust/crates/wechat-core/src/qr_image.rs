//! QR code images the daemon returns or draws itself.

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
    let qr = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium)
        .map_err(|_| anyhow::anyhow!(wechat_error::codes::GROUP_QR_CODE_UNAVAILABLE))?;
    let scale = 6;
    let border = 4;
    let size = (qr.size() + border * 2) as u32 * scale;
    let image = image::RgbImage::from_fn(size, size, |x, y| {
        let dark = qr.get_module(
            x as i32 / scale as i32 - border,
            y as i32 / scale as i32 - border,
        );
        image::Rgb(if dark { [0, 0, 0] } else { [255, 255, 255] })
    });
    let mut bytes = std::io::Cursor::new(vec![]);
    image.write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}
