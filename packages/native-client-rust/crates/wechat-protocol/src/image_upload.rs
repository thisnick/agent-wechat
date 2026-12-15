//! Chat image (message type 3) uploads: the copies an image message offers and the CDN
//! requests that carry them. The official clients upload an image in one of two shapes:
//!
//! - **With an original** ([`PreparedImageUpload`]): the upload carries the original as
//!   `filetype` 1, and its first request also carries the standard copy (`midimg*`) and the
//!   thumbnail.
//! - **Without one** ([`PreparedStandardImageUpload`]): the upload carries the standard copy as
//!   `filetype` 2, and its first request also carries the thumbnail. This is what Android sends
//!   when "Full Image" is off.
//!
//! The original and standard copies may be JPEG or PNG; the CDN request marks neither format
//! (`file_format` and `mid_format` are 0 for both). The thumbnail is always a JPEG. Every copy
//! of one image is encrypted with the same key.
use super::*;
use std::io::Cursor;

/// One copy of an image carried inside the upload of another: a standard copy or thumbnail.
#[derive(Clone, Serialize, Deserialize)]
pub struct PreparedVariant {
    pub encrypted: Vec<u8>,
    pub plaintext_bytes: u32,
    pub width: u32,
    pub height: u32,
    pub md5: String,
    pub sha256: String,
    pub checksum: u32,
    pub encrypted_checksum: u32,
}
/// An image to send with an original: the original, its standard copy and its thumbnail.
#[derive(Clone, Serialize, Deserialize)]
pub struct PreparedImageUpload {
    pub original: PreparedUpload,
    pub standard: PreparedVariant,
    pub thumbnail: PreparedVariant,
    pub width: u32,
    pub height: u32,
}
/// An image to send without an original: its standard copy, which the upload carries as
/// `filetype` 2, and its thumbnail.
#[derive(Clone, Serialize, Deserialize)]
pub struct PreparedStandardImageUpload {
    /// The standard copy, a JPEG or PNG.
    pub standard: PreparedUpload,
    /// The thumbnail, a JPEG encrypted with the standard copy's key.
    pub thumbnail: PreparedVariant,
    /// Width of the standard copy in pixels.
    pub width: u32,
    /// Height of the standard copy in pixels.
    pub height: u32,
}

/// Dimensions of an original or standard copy: a JPEG, which is inspected, or a PNG, read from
/// its header. The caller has already decoded the image it made the copy from.
fn copy_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_NATIVE_UPLOAD_BYTES,
        "Image copy outside upload limit"
    );
    match image::guess_format(bytes)? {
        image::ImageFormat::Jpeg => {
            let inspection = inspect_image(bytes)?;
            ensure!(
                inspection.content_type == "image/jpeg",
                "Expected a JPEG image copy"
            );
            Ok((inspection.width, inspection.height))
        }
        image::ImageFormat::Png => header_dimensions(bytes),
        _ => bail!("Expected a JPEG or PNG image copy"),
    }
}
/// Dimensions from a JPEG or PNG header, without decoding its pixels.
fn header_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    let format = image::guess_format(bytes)?;
    ensure!(
        matches!(format, image::ImageFormat::Jpeg | image::ImageFormat::Png),
        "Expected a JPEG or PNG image copy"
    );
    let (width, height) =
        image::ImageReader::with_format(Cursor::new(bytes), format).into_dimensions()?;
    ensure!(width > 0 && height > 0, "Image copy has no pixels");
    Ok((width, height))
}
/// Dimensions of a thumbnail: a decodable JPEG of at most 65,520 bytes and 4,096 pixels a side.
fn jpeg_dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    use image::GenericImageView;
    ensure!(
        !bytes.is_empty() && bytes.len() <= 65520,
        "JPEG variant outside small-object profile"
    );
    ensure!(
        image::guess_format(bytes)? == image::ImageFormat::Jpeg,
        "Expected JPEG variant"
    );
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode()?;
    let (w, h) = image.dimensions();
    ensure!(
        w > 0 && h > 0 && w <= 4096 && h <= 4096,
        "JPEG dimensions outside limit"
    );
    Ok((w, h))
}

impl PreparedVariant {
    /// A thumbnail, checked with [`jpeg_dimensions`].
    pub(super) fn new(raw: &[u8], key: &[u8]) -> Result<Self> {
        Self::with_dimensions(raw, key, jpeg_dimensions(raw)?)
    }
    /// A standard copy carried with an original, checked with [`copy_dimensions`].
    fn new_standard(raw: &[u8], key: &[u8]) -> Result<Self> {
        Self::with_dimensions(raw, key, copy_dimensions(raw)?)
    }
    fn with_dimensions(raw: &[u8], key: &[u8], (width, height): (u32, u32)) -> Result<Self> {
        let encrypted = ecb_encrypt(raw, key)?;
        Ok(Self {
            checksum: adler32_zero(raw),
            encrypted_checksum: adler32_zero(&encrypted),
            encrypted,
            plaintext_bytes: raw.len() as u32,
            width,
            height,
            md5: hex::encode(md5(raw)),
            sha256: hex::encode(sha256(raw)),
        })
    }
    /// Check a thumbnail against its encrypted bytes.
    pub(super) fn validate(&self, key: &[u8]) -> Result<()> {
        self.validate_with(key, jpeg_dimensions)
    }
    fn validate_standard(&self, key: &[u8]) -> Result<()> {
        self.validate_with(key, header_dimensions)
    }
    fn validate_with(&self, key: &[u8], dimensions: fn(&[u8]) -> Result<(u32, u32)>) -> Result<()> {
        let raw = decrypt_cdn(&self.encrypted, key)?;
        let (w, h) = dimensions(&raw)?;
        ensure!(
            raw.len() == self.plaintext_bytes as usize
                && w == self.width
                && h == self.height
                && hex::encode(md5(&raw)) == self.md5
                && hex::encode(sha256(&raw)) == self.sha256
                && adler32_zero(&raw) == self.checksum
                && adler32_zero(&self.encrypted) == self.encrypted_checksum,
            "Prepared image variant mismatch"
        );
        Ok(())
    }
}

/// Whether a `thumbnail` fits the image copy of `width` x `height` it previews. A thumbnail of
/// a copy with an EXIF rotation is drawn upright, so its edges may be the copy's exchanged.
fn thumbnail_fits(thumbnail: &PreparedVariant, width: u32, height: u32) -> bool {
    let (w, h) = (thumbnail.width, thumbnail.height);
    ((w <= width && h <= height) || (w <= height && h <= width)) && w <= 320 && h <= 320
}

impl PreparedImageUpload {
    /// Rebuild exactly the same encrypted upload from the copies and durable upload material.
    /// The original and standard copies may be JPEG or PNG; the thumbnail is a JPEG.
    pub fn with_material(
        original: &[u8],
        standard: &[u8],
        thumbnail: &[u8],
        file_name: &str,
        destination: &str,
        key: &[u8],
        file_key: &str,
    ) -> Result<Self> {
        let (width, height) = copy_dimensions(original)?;
        let original = PreparedUpload::with_material(
            original,
            MediaQuality::Original,
            file_name,
            destination,
            key,
            file_key,
        )?;
        let standard = PreparedVariant::new_standard(standard, key)?;
        let thumbnail = PreparedVariant::new(thumbnail, key)?;
        let p = Self {
            original,
            standard,
            thumbnail,
            width,
            height,
        };
        p.validate()?;
        Ok(p)
    }
    /// Supplied copies must be independent real images. This function checks them but does not
    /// resize or invent an unsupplied representation.
    pub fn prepare(
        original: &[u8],
        standard: &[u8],
        thumbnail: &[u8],
        file_name: &str,
        destination: &str,
    ) -> Result<Self> {
        Self::with_material(
            original,
            standard,
            thumbnail,
            file_name,
            destination,
            &random::<16>()?,
            &hex::encode(random::<16>()?),
        )
    }
    pub(super) fn validate(&self) -> Result<()> {
        self.original.validate()?;
        let raw = decrypt_cdn(&self.original.encrypted, &self.original.aes_key)?;
        ensure!(
            header_dimensions(&raw)? == (self.width, self.height),
            "Prepared original dimensions differ"
        );
        self.standard.validate_standard(&self.original.aes_key)?;
        self.thumbnail.validate(&self.original.aes_key)?;
        ensure!(
            self.original.plaintext_bytes <= MAX_NATIVE_UPLOAD_BYTES as u32
                // A preview of a rotated camera original is drawn upright, so its
                // edges may be the original's stored edges exchanged.
                && ((self.standard.width <= self.width && self.standard.height <= self.height)
                    || (self.standard.width <= self.height
                        && self.standard.height <= self.width))
                && thumbnail_fits(&self.thumbnail, self.standard.width, self.standard.height),
            "Invalid image variant sizes"
        );
        Ok(())
    }
}

impl PreparedStandardImageUpload {
    /// Rebuild exactly the same encrypted upload from the copies and durable upload material.
    /// The standard copy may be a JPEG or PNG; the thumbnail is a JPEG.
    pub fn with_material(
        standard: &[u8],
        thumbnail: &[u8],
        file_name: &str,
        destination: &str,
        key: &[u8],
        file_key: &str,
    ) -> Result<Self> {
        let (width, height) = copy_dimensions(standard)?;
        let standard = PreparedUpload::with_material(
            standard,
            MediaQuality::Standard,
            file_name,
            destination,
            key,
            file_key,
        )?;
        let thumbnail = PreparedVariant::new(thumbnail, key)?;
        let p = Self {
            standard,
            thumbnail,
            width,
            height,
        };
        p.validate()?;
        Ok(p)
    }
    /// [`Self::with_material`] with new random upload material.
    pub fn prepare(
        standard: &[u8],
        thumbnail: &[u8],
        file_name: &str,
        destination: &str,
    ) -> Result<Self> {
        Self::with_material(
            standard,
            thumbnail,
            file_name,
            destination,
            &random::<16>()?,
            &hex::encode(random::<16>()?),
        )
    }
    fn validate(&self) -> Result<()> {
        self.standard.validate()?;
        ensure!(
            self.standard.kind == MediaQuality::Standard,
            "Expected a standard image copy"
        );
        let raw = decrypt_cdn(&self.standard.encrypted, &self.standard.aes_key)?;
        ensure!(
            header_dimensions(&raw)? == (self.width, self.height),
            "Prepared standard copy dimensions differ"
        );
        self.thumbnail.validate(&self.standard.aes_key)?;
        ensure!(
            thumbnail_fits(&self.thumbnail, self.width, self.height),
            "Invalid image variant sizes"
        );
        Ok(())
    }
}

impl CdnClient {
    /// Asynchronously upload an image's prepared copies (original, standard,
    /// and thumbnail) using a pluggable [`HttpTransport`] and [`Clock`].
    pub async fn upload_image_async(
        &self,
        p: &PreparedImageUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<UploadedImage> {
        self.upload_image_with_progress_async(p, http, clock, |_, _| Ok(()))
            .await
    }
    /// Asynchronously upload an image's original, standard, and thumbnail
    /// copies while reporting cumulative encrypted original bytes sent.
    pub async fn upload_image_with_progress_async(
        &self,
        p: &PreparedImageUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedImage> {
        p.validate()?;
        let id = self
            .upload_image_copies(&p.original, http, clock, &mut progress, |f| {
                add_thumbnail(f, &p.thumbnail);
                for (k, v) in [
                    ("imgheight", p.height as u64),
                    ("imgwidth", p.width as u64),
                    ("midimgrawsize", p.standard.plaintext_bytes as u64),
                    ("midimgtotalsize", p.standard.encrypted.len() as u64),
                    ("midimgchecksum", p.standard.encrypted_checksum as u64),
                    ("file_format", 0),
                    ("mid_format", 0),
                ] {
                    put(f, k, v);
                }
                f.insert("midimgmd5".into(), p.standard.md5.as_bytes().to_vec());
                f.insert("midimgdata".into(), p.standard.encrypted.clone());
            })
            .await?;
        Ok(UploadedImage {
            original: Some(uploaded_primary(
                &p.original,
                &id,
                Some(p.width),
                Some(p.height),
            )),
            standard: uploaded_variant(&p.original, &p.standard, &id, MediaQuality::Standard),
            thumbnail: uploaded_variant(&p.original, &p.thumbnail, &id, MediaQuality::Thumbnail),
        })
    }
    /// Asynchronously upload an image without an original: its standard copy and thumbnail.
    pub async fn upload_standard_image_async(
        &self,
        p: &PreparedStandardImageUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<UploadedImage> {
        self.upload_standard_image_with_progress_async(p, http, clock, |_, _| Ok(()))
            .await
    }
    /// Asynchronously upload an image without an original while reporting cumulative encrypted
    /// standard-copy bytes sent.
    pub async fn upload_standard_image_with_progress_async(
        &self,
        p: &PreparedStandardImageUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<UploadedImage> {
        p.validate()?;
        let id = self
            .upload_image_copies(&p.standard, http, clock, &mut progress, |f| {
                add_thumbnail(f, &p.thumbnail);
                put(f, "file_format", 0);
                put(f, "mid_format", 0);
            })
            .await?;
        Ok(UploadedImage {
            original: None,
            standard: uploaded_primary(&p.standard, &id, Some(p.width), Some(p.height)),
            thumbnail: uploaded_variant(&p.standard, &p.thumbnail, &id, MediaQuality::Thumbnail),
        })
    }
    /// Upload `primary` in chunks, adding `first_request`'s fields to the first, and return the
    /// file ID the CDN gave it.
    async fn upload_image_copies(
        &self,
        primary: &PreparedUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: &mut impl FnMut(u64, Option<u64>) -> Result<()>,
        first_request: impl Fn(&mut CdnFields),
    ) -> Result<String> {
        let primary = UploadRef::Memory(primary);
        let total = primary.encrypted_len();
        let mut session = self.async_session(http, clock);
        let mut file_id = None;
        let mut chunks = primary.chunks();
        let mut sequence = 0u32;
        while chunks.position() < total {
            let start = chunks.position();
            sequence += 1;
            progress(start as u64, Some(total as u64))?;
            let chunk = chunks.next_async(UPLOAD_CHUNK).await?;
            let end = start + chunk.len() - 1;
            let mut f = upload_fields(&self.config, primary, sequence, start, &chunk)?;
            f.insert("filedata".into(), chunk.to_vec());
            if start == 0 {
                first_request(&mut f);
            }
            let reply = session
                .post("/uploadv3", &f, || {
                    progress(start as u64, Some(total as u64))
                })
                .await?;
            validate_upload_reply(&reply, sequence, start, end, &mut file_id)?;
            if end + 1 < total {
                progress((end + 1) as u64, Some(total as u64))?;
            }
        }
        file_id.ok_or_else(|| anyhow::anyhow!("Image upload returned no file identifier"))
    }
}

#[cfg(test)]
#[path = "image_upload_tests.rs"]
mod tests;
