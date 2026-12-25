use crate::{
    CachedBytes, CachedImage, ImageQuality, ProfileError, ProfileReader, Result, SourceMessageId,
    VerifiedImageQuality,
};
use image::{ImageFormat, ImageReader, Limits};
use md5::{Digest, Md5};
use quick_xml::{events::Event, Reader};
use rusqlite::OptionalExtension;
use sha2::Sha256;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read},
    path::{Component, Path},
};

const MAX_JPEG_BYTES: usize = 25 * 1024 * 1024 - 17;
const MAX_STILL_EDGE: u32 = 32_768;
const MAX_JPEG_PIXELS: u64 = 64_000_000;
const MAX_PNG_PIXELS: u64 = 16_777_216;

pub(crate) fn validate_image(bytes: &[u8]) -> Result<(String, u32, u32)> {
    if bytes.starts_with(b"wxgf")
        || bytes.starts_with(b"GIF8")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
    {
        let inspection =
            wechat_media::inspect_image(bytes).map_err(|_| ProfileError::InvalidMetadata)?;
        return Ok((inspection.content_type, inspection.width, inspection.height));
    }
    let dim_reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| ProfileError::InvalidMetadata)?;
    let format = dim_reader.format().ok_or(ProfileError::InvalidMetadata)?;
    let (mime, max_bytes, max_pixels) = match format {
        ImageFormat::Jpeg => ("image/jpeg", MAX_JPEG_BYTES, MAX_JPEG_PIXELS),
        ImageFormat::Png => ("image/png", wechat_media::MAX_IMAGE_BYTES, MAX_PNG_PIXELS),
        _ => return Err(ProfileError::InvalidMetadata),
    };
    if bytes.len() <= max_bytes {
        let inspection =
            wechat_media::inspect_image(bytes).map_err(|_| ProfileError::InvalidMetadata)?;
        if inspection.content_type != mime {
            return Err(ProfileError::InvalidMetadata);
        }
        return Ok((inspection.content_type, inspection.width, inspection.height));
    }
    // Legacy oversize `.dat` payloads (>25 MiB JPEG / >16 MiB PNG) fall back to
    // bounded full-image decoding while enforcing the same edge and pixel caps.
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_STILL_EDGE);
    limits.max_image_height = Some(MAX_STILL_EDGE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    let mut dim_reader = dim_reader;
    dim_reader.limits(limits.clone());
    let (width, height) = dim_reader
        .into_dimensions()
        .map_err(|_| ProfileError::InvalidMetadata)?;
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > MAX_STILL_EDGE
        || height > MAX_STILL_EDGE
        || pixels > max_pixels
    {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| ProfileError::InvalidMetadata)?;
    if (decoded.width(), decoded.height()) != (width, height) {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok((mime.into(), width, height))
}
fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && Path::new(s).components().count() == 1
        && Path::new(s)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && !s.contains(['\\', '\0'])
}
fn stem(s: &str) -> Option<String> {
    let s = s.strip_suffix(".dat").unwrap_or(s);
    let s = s
        .strip_suffix("_h")
        .or_else(|| s.strip_suffix("_t"))
        .unwrap_or(s);
    if s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()) {
        Some(s.to_ascii_lowercase())
    } else {
        None
    }
}
fn cache_variant_suffix(file_name: &str) -> Option<&'static str> {
    let base = file_name.strip_suffix(".dat")?;
    let (base, suffix) = if let Some(s) = base.strip_suffix("_h") {
        (s, "_h")
    } else if let Some(s) = base.strip_suffix("_t") {
        (s, "_t")
    } else {
        (base, "unsuffixed")
    };
    (base.len() == 32 && base.bytes().all(|c| c.is_ascii_hexdigit())).then_some(suffix)
}
pub(crate) fn image_md5(xml: &str) -> Result<Option<String>> {
    if xml.len() > 16 * 1024 * 1024 {
        return Err(ProfileError::ResourceLimit);
    }
    let mut reader = Reader::from_str(xml);
    let mut value = None;
    let mut count = 0;
    loop {
        match reader.read_event() {
            Ok(Event::DocType(_)) => return Err(ProfileError::InvalidMetadata),
            Ok(Event::Start(e) | Event::Empty(e)) => {
                count += 1;
                if count > 100000 {
                    return Err(ProfileError::ResourceLimit);
                }
                if e.name().as_ref() == b"img" {
                    for a in e.attributes() {
                        let a = a.map_err(|_| ProfileError::InvalidMetadata)?;
                        if a.key.as_ref() == b"md5" {
                            let s = std::str::from_utf8(a.value.as_ref())
                                .map_err(|_| ProfileError::InvalidMetadata)?
                                .to_ascii_lowercase();
                            if s.is_empty() {
                                continue;
                            }
                            if s.len() != 32
                                || !s.bytes().all(|c| c.is_ascii_hexdigit())
                                || value.replace(s).is_some()
                            {
                                return Err(ProfileError::InvalidMetadata);
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return Err(ProfileError::InvalidMetadata),
        }
    }
    Ok(value)
}
struct ImageResources {
    base: String,
    peer_directory: String,
    details: BTreeMap<String, u64>,
}
struct DecodedDatImage {
    encoded_len: usize,
    plain: Vec<u8>,
    mime: String,
    width: u32,
    height: u32,
}
impl ProfileReader {
    fn image_resources(
        &self,
        id: &SourceMessageId,
        local: i64,
        row: &crate::RawFields,
    ) -> Result<Option<ImageResources>> {
        let databases = self
            .snapshot
            .inventory
            .iter()
            .filter(|d| d.relative_path.rsplit('/').next() == Some("message_resource.db"))
            .collect::<Vec<_>>();
        if databases.is_empty() {
            return Ok(None);
        }
        if databases.len() != 1 {
            return Err(ProfileError::InvalidMetadata);
        }
        let message = self.message(id, None)?;
        let peer = message.peer.ok_or(ProfileError::InvalidMetadata)?;
        let time = crate::reader::num(row, "create_time").ok_or(ProfileError::InvalidMetadata)?;
        let server = crate::reader::num(row, "server_id").ok_or(ProfileError::InvalidMetadata)?;
        let c = self.snapshot.open(&databases[0].relative_path)?;
        let rows=c.prepare("SELECT r.message_id,r.packed_info FROM MessageResourceInfo r JOIN ChatName2Id n ON n.rowid=r.chat_id WHERE n.user_name=?1 AND r.message_local_id=?2 AND r.message_create_time=?3 AND r.message_svr_id=?4 LIMIT 2")?.query_map(rusqlite::params![peer,local,time,server],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Vec<u8>>(1)?)))?.collect::<std::result::Result<Vec<_>,_>>()?;
        if rows.is_empty() {
            return Ok(None);
        }
        if rows.len() != 1 {
            return Err(ProfileError::InvalidMetadata);
        }
        let (resource, packed) = &rows[0];
        let mut bases = BTreeSet::new();
        for (field, wire, inner) in crate::reader::protobuf_fields(packed)? {
            if field == 2 && wire == 2 {
                for (f, w, b) in crate::reader::protobuf_fields(inner)? {
                    if f == 1 && w == 2 {
                        let base =
                            std::str::from_utf8(b).map_err(|_| ProfileError::InvalidMetadata)?;
                        if !crate::media::digest_hex(base, 32) {
                            return Err(ProfileError::InvalidMetadata);
                        }
                        bases.insert(base.to_ascii_lowercase());
                    }
                }
            }
        }
        if bases.len() != 1 {
            return Err(ProfileError::InvalidMetadata);
        }
        let mut details = BTreeMap::new();
        for row in c
            .prepare("SELECT type,size,status FROM MessageResourceDetail WHERE message_id=?1")?
            .query_map([resource], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
        {
            let (kind, size, status) = row?;
            let suffix = match kind {
                65537 => "_h",
                131073 => "",
                262145 => "_t",
                _ => continue,
            };
            if status == 1 && size > 0 && details.insert(suffix.to_owned(), size as u64).is_some() {
                return Err(ProfileError::InvalidMetadata);
            }
        }
        Ok(Some(ImageResources {
            base: bases.pop_first().ok_or(ProfileError::InvalidMetadata)?,
            peer_directory: format!("{:x}", Md5::digest(peer.as_bytes())),
            details,
        }))
    }
    /// Resolve one exact local message through its message-resource binding or
    /// advertised original hash and hardlink namespace. Ambiguous groups are
    /// rejected. Standard and Thumbnail require the exact resource
    /// basename/type/status/encoded-size join; Original accepts either that
    /// exact resource join (type 65537, including server-transcoded JPEG
    /// copies) or the XML content MD5. A filename suffix alone is not a quality
    /// proof.
    ///
    /// Ambiguity rejection applies to the message's own message-resource group
    /// when no original copy verifies by MD5. For `Original` and `Best`, when
    /// the message's own copy is missing or its resource lookup fails for a
    /// non-I/O reason, lookup falls back to the XML content MD5 across
    /// `image_hardlink_info_v4` and returns the first verified copy (otherwise
    /// returning the first error; `Best` falls back to the message's own
    /// verified copy if MD5 lookup fails for any non-I/O reason).
    pub fn cached_image(&self, id: &SourceMessageId, quality: ImageQuality) -> Result<CachedImage> {
        if !crate::schema::message_table(&id.table) {
            return Err(ProfileError::InvalidQuery);
        }
        let local = id
            .local_id
            .parse::<i64>()
            .map_err(|_| ProfileError::InvalidQuery)?;
        let c = self.snapshot.open(&id.database)?;
        let q = crate::schema::quote_identifier(&id.table);
        let row = c
            .query_row(
                &format!("SELECT * FROM {q} WHERE local_id=?1"),
                [local],
                super::reader::raw,
            )
            .optional()?
            .ok_or(ProfileError::NotCached)?;
        if super::reader::num(&row, "local_type").map(|n| n & 0x7fffffff) != Some(3) {
            return Err(ProfileError::InvalidQuery);
        }
        let decoded = super::reader::decode(
            &row,
            "message_content",
            "WCDB_CT_message_content",
            self.snapshot.options.max_blob_bytes,
        )?;
        let hash = image_md5(
            decoded
                .text
                .as_deref()
                .ok_or(ProfileError::InvalidMetadata)?,
        )?;
        let resource = self.image_resources(id, local, &row)?;
        if matches!(quality, ImageQuality::Standard | ImageQuality::Thumbnail) && resource.is_none()
        {
            return Err(ProfileError::ImageQualityUnavailable);
        }
        if resource.is_none() && hash.is_none() {
            return Err(ProfileError::NotCached);
        }
        let hard = self
            .snapshot
            .inventory
            .iter()
            .filter(|d| d.relative_path.rsplit('/').next() == Some("hardlink.db"))
            .collect::<Vec<_>>();
        if hard.len() != 1 {
            return Err(ProfileError::NotCached);
        }
        let hardlink = self.snapshot.open(&hard[0].relative_path)?;
        let by_resource = resource
            .as_ref()
            .map(|r| self.cached_image_by_resource(id, &hardlink, r, hash.as_deref(), quality));
        let fallback_original_by_md5 = |first_err: ProfileError| -> Result<CachedImage> {
            if matches!(first_err, ProfileError::Io(_)) {
                return Err(first_err);
            }
            let Some(expected) = hash.as_deref() else {
                return Err(first_err);
            };
            match self.cached_original_by_md5(id, &hardlink, expected) {
                Ok(orig) => Ok(orig),
                Err(err @ ProfileError::Io(_)) => Err(err),
                Err(err) if matches!(first_err, ProfileError::NotCached) => Err(err),
                Err(_) => Err(first_err),
            }
        };
        match quality {
            ImageQuality::Standard | ImageQuality::Thumbnail => {
                by_resource.unwrap_or(Err(ProfileError::ImageQualityUnavailable))
            }
            ImageQuality::Original => match by_resource {
                Some(Ok(img)) => Ok(img),
                Some(Err(err)) => fallback_original_by_md5(err),
                None => fallback_original_by_md5(ProfileError::NotCached),
            },
            ImageQuality::Best => match by_resource {
                Some(Ok(img)) if img.quality == VerifiedImageQuality::Original => Ok(img),
                Some(Ok(fallback)) => match hash.as_deref() {
                    Some(expected) => match self.cached_original_by_md5(id, &hardlink, expected) {
                        Ok(orig) => Ok(orig),
                        Err(err @ ProfileError::Io(_)) => Err(err),
                        Err(_) => Ok(fallback),
                    },
                    None => Ok(fallback),
                },
                Some(Err(err)) => fallback_original_by_md5(err),
                None => fallback_original_by_md5(ProfileError::NotCached),
            },
        }
    }

    fn open_attach_img_dir(&self, d1: &str, d2: &str) -> Result<Option<std::path::PathBuf>> {
        let directory = self
            .snapshot
            .location
            .root
            .join("msg/attach")
            .join(d1)
            .join(d2)
            .join("Img");
        let mut current = self.snapshot.location.root.clone();
        let parts = directory
            .strip_prefix(&current)
            .map_err(|_| ProfileError::InvalidMetadata)?
            .components()
            .map(|p| p.as_os_str().to_owned())
            .collect::<Vec<_>>();
        for part in parts {
            current.push(part);
            let m = match fs::symlink_metadata(&current) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            if !m.is_dir() || wechat_platform::is_link(&m) {
                return Err(ProfileError::UnsupportedFile);
            }
        }
        Ok(Some(directory))
    }

    fn read_cached_dat_image(&self, p: &Path) -> Result<Option<DecodedDatImage>> {
        let m = match fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if !m.is_file() || wechat_platform::is_link(&m) {
            return Err(ProfileError::UnsupportedFile);
        }
        if m.len() > crate::MAX_DAT_PLAINTEXT_BYTES as u64 + 31 {
            return Err(ProfileError::ResourceLimit);
        }
        let before = m.modified()?;
        let mut data = Vec::with_capacity(m.len() as usize);
        fs::File::open(p)?
            .take(crate::MAX_DAT_PLAINTEXT_BYTES as u64 + 32)
            .read_to_end(&mut data)?;
        if data.len() > crate::MAX_DAT_PLAINTEXT_BYTES + 31 {
            return Err(ProfileError::ResourceLimit);
        }
        let after = fs::metadata(p)?;
        if before != after.modified()? || m.len() != after.len() {
            return Err(ProfileError::SourceChanged);
        }
        let (plain, _) = self.decode_dat(&data)?;
        let (mime, width, height) = validate_image(&plain)?;
        Ok(Some(DecodedDatImage {
            encoded_len: data.len(),
            plain,
            mime,
            width,
            height,
        }))
    }

    fn cached_image_by_resource(
        &self,
        id: &SourceMessageId,
        hardlink: &rusqlite::Connection,
        r: &ImageResources,
        hash: Option<&str>,
        quality: ImageQuality,
    ) -> Result<CachedImage> {
        let query = "SELECT a.username,b.username,h.file_name \
                     FROM image_hardlink_info_v4 h \
                     JOIN dir2id a ON a.rowid=h.dir1 \
                     JOIN dir2id b ON b.rowid=h.dir2 \
                     WHERE a.username=?1 AND h.file_name IN(?2,?3,?4) LIMIT 201";
        let mut s = hardlink.prepare(query)?;
        let args = [
            r.peer_directory.as_str(),
            &format!("{}.dat", r.base),
            &format!("{}_h.dat", r.base),
            &format!("{}_t.dat", r.base),
        ];
        let rows = s
            .query_map(rusqlite::params_from_iter(args), |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if rows.len() > 200 {
            return Err(ProfileError::ResourceLimit);
        }
        let mut groups = BTreeSet::new();
        for (d1, d2, file) in rows {
            let (Some(d1), Some(d2), Some(file)) = (d1, d2, file) else {
                return Err(ProfileError::InvalidMetadata);
            };
            if !component(&d1) || !component(&d2) || !component(&file) {
                return Err(ProfileError::InvalidMetadata);
            }
            if let Some(base) = stem(&file) {
                groups.insert((d1, d2, base));
            }
        }
        if groups.len() != 1 {
            return Err(if groups.is_empty() {
                ProfileError::NotCached
            } else {
                ProfileError::InvalidMetadata
            });
        }
        let (d1, d2, base) = groups.into_iter().next().unwrap();
        let Some(directory) = self.open_attach_img_dir(&d1, &d2)? else {
            return Err(ProfileError::NotCached);
        };
        let mut variants = Vec::new();
        for suffix in ["", "_h", "_t"] {
            let Some(DecodedDatImage {
                encoded_len,
                plain,
                mime,
                width,
                height,
            }) = self.read_cached_dat_image(&directory.join(format!("{base}{suffix}.dat")))?
            else {
                continue;
            };
            let original =
                hash.is_some_and(|expected| format!("{:x}", Md5::digest(&plain)) == expected);
            let role =
                if r.base == base && r.details.get(suffix).copied() == Some(encoded_len as u64) {
                    match suffix {
                        "_h" => VerifiedImageQuality::Original,
                        "" => VerifiedImageQuality::Standard,
                        "_t" => VerifiedImageQuality::Thumbnail,
                        _ => VerifiedImageQuality::Unknown,
                    }
                } else {
                    VerifiedImageQuality::Unknown
                };
            // Equal bytes can legitimately occupy multiple advertised roles. Honor
            // an explicit resource-bound role before comparing original content.
            let verified = match quality {
                ImageQuality::Original if role == VerifiedImageQuality::Original => role,
                ImageQuality::Standard if role == VerifiedImageQuality::Standard => role,
                ImageQuality::Thumbnail if role == VerifiedImageQuality::Thumbnail => role,
                _ if original => VerifiedImageQuality::Original,
                _ => role,
            };
            if match quality {
                ImageQuality::Original => verified != VerifiedImageQuality::Original,
                ImageQuality::Standard => verified != VerifiedImageQuality::Standard,
                ImageQuality::Thumbnail => verified != VerifiedImageQuality::Thumbnail,
                ImageQuality::Best => false,
            } {
                continue;
            }
            variants.push(CachedImage {
                media: CachedBytes {
                    media_type: mime,
                    sha256: hex::encode(Sha256::digest(&plain)),
                    bytes: plain,
                    source_database: id.database.clone(),
                    source_table: id.table.clone(),
                },
                quality: verified,
                width,
                height,
                cache_variant: if suffix.is_empty() {
                    "unsuffixed".into()
                } else {
                    suffix.into()
                },
            });
        }
        variants.sort_by_key(|v| {
            (
                match v.quality {
                    VerifiedImageQuality::Original => 3u8,
                    VerifiedImageQuality::Standard => 2,
                    VerifiedImageQuality::Thumbnail => 1,
                    VerifiedImageQuality::Unknown => 0,
                },
                u64::from(v.width) * u64::from(v.height),
                v.media.bytes.len(),
            )
        });
        variants.pop().ok_or(ProfileError::NotCached)
    }

    /// Resolve a message's advertised original by content MD5 across `image_hardlink_info_v4`.
    /// Missing, malformed, or mismatched candidates are skipped so the first verified copy is
    /// returned without reading further files; if no copy verifies, the remembered error
    /// (preferring local I/O errors) is returned, or `NotCached` when none exist on disk.
    fn cached_original_by_md5(
        &self,
        id: &SourceMessageId,
        hardlink: &rusqlite::Connection,
        expected: &str,
    ) -> Result<CachedImage> {
        let query = "SELECT a.username,b.username,h.file_name \
                     FROM image_hardlink_info_v4 h \
                     JOIN dir2id a ON a.rowid=h.dir1 \
                     JOIN dir2id b ON b.rowid=h.dir2 \
                     WHERE lower(h.md5)=?1 LIMIT 201";
        let mut s = hardlink.prepare(query)?;
        let rows = s
            .query_map([expected], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if rows.len() > 200 {
            return Err(ProfileError::ResourceLimit);
        }
        let mut first_error: Option<ProfileError> = None;
        let mut record_error = |err: ProfileError| {
            let keep_existing_io = matches!(first_error, Some(ProfileError::Io(_)));
            if !keep_existing_io && (first_error.is_none() || matches!(err, ProfileError::Io(_))) {
                first_error = Some(err);
            }
        };
        let mut candidates = BTreeSet::new();
        for (d1, d2, file) in rows {
            let (Some(d1), Some(d2), Some(file)) = (d1, d2, file) else {
                record_error(ProfileError::InvalidMetadata);
                continue;
            };
            if !component(&d1) || !component(&d2) || !component(&file) {
                record_error(ProfileError::InvalidMetadata);
                continue;
            }
            if let Some(suffix) = cache_variant_suffix(&file) {
                // Check `_h.dat` copies before other suffixes so the reported
                // cache_variant reflects an original-slot file when one verifies.
                candidates.insert((suffix != "_h", d1, d2, file));
            }
        }
        for (_, d1, d2, file) in candidates {
            let Some(suffix) = cache_variant_suffix(&file) else {
                continue;
            };
            let directory = match self.open_attach_img_dir(&d1, &d2) {
                Ok(Some(directory)) => directory,
                Ok(None) => continue,
                Err(err) => {
                    record_error(err);
                    continue;
                }
            };
            let DecodedDatImage {
                plain,
                mime,
                width,
                height,
                ..
            } = match self.read_cached_dat_image(&directory.join(&file)) {
                Ok(Some(decoded)) => decoded,
                Ok(None) => continue,
                Err(err) => {
                    record_error(err);
                    continue;
                }
            };
            if format!("{:x}", Md5::digest(&plain)) != expected {
                record_error(ProfileError::InvalidMetadata);
                continue;
            }
            return Ok(CachedImage {
                media: CachedBytes {
                    media_type: mime,
                    sha256: hex::encode(Sha256::digest(&plain)),
                    bytes: plain,
                    source_database: id.database.clone(),
                    source_table: id.table.clone(),
                },
                quality: VerifiedImageQuality::Original,
                width,
                height,
                cache_variant: suffix.into(),
            });
        }
        Err(first_error.unwrap_or(ProfileError::NotCached))
    }
}

#[cfg(test)]
mod codec_tests {
    use super::*;

    #[test]
    fn legacy_jpeg_png_profile_dimension_limits_are_unchanged() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png] {
            let mut encoded = Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(5000, 1)
                .write_to(&mut encoded, format)
                .unwrap();
            let (_, width, height) = validate_image(encoded.get_ref()).unwrap();
            assert_eq!((width, height), (5000, 1));
        }
    }

    #[test]
    fn additional_image_formats_use_shared_bounded_inspection() {
        let webp = include_bytes!("../tests/fixtures/two-frame.webp");
        assert_eq!(validate_image(webp).unwrap(), ("image/webp".into(), 12, 8));
        let wxgf = include_bytes!("../tests/fixtures/static.wxgf");
        assert_eq!(
            validate_image(wxgf).unwrap(),
            ("image/x-wxgf".into(), 32, 24)
        );
    }

    #[test]
    fn tall_jpeg_and_png_images_pass_profile_validation_and_bounds_hold() {
        let encode_rgb = |width, height, format| {
            let mut encoded = Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(width, height)
                .write_to(&mut encoded, format)
                .unwrap();
            encoded.into_inner()
        };

        for (format, mime) in [
            (ImageFormat::Jpeg, "image/jpeg"),
            (ImageFormat::Png, "image/png"),
        ] {
            let tall = encode_rgb(16, 32_768, format);
            assert_eq!(validate_image(&tall).unwrap(), (mime.into(), 16, 32_768));
            let too_wide = encode_rgb(32_769, 16, format);
            assert!(matches!(
                validate_image(&too_wide),
                Err(ProfileError::InvalidMetadata)
            ));
        }

        let extra_tall_jpeg = encode_rgb(1080, 20_000, ImageFormat::Jpeg);
        assert_eq!(
            validate_image(&extra_tall_jpeg).unwrap(),
            ("image/jpeg".into(), 1080, 20_000)
        );
        // A 50 MP RGB8 JPEG (150 MB full RGB8 decode > 128 MiB max_alloc) still passes
        // profile validation via reduced-resolution inspection in wechat-media.
        let fifty_mp_jpeg = encode_rgb(2_500, 20_000, ImageFormat::Jpeg);
        assert_eq!(
            validate_image(&fifty_mp_jpeg).unwrap(),
            ("image/jpeg".into(), 2_500, 20_000)
        );

        let encode_luma = |width, height, format| {
            let mut encoded = Cursor::new(Vec::new());
            image::DynamicImage::new_luma8(width, height)
                .write_to(&mut encoded, format)
                .unwrap();
            encoded.into_inner()
        };
        assert!(matches!(
            validate_image(&encode_luma(32_768, 2_000, ImageFormat::Jpeg)),
            Err(ProfileError::InvalidMetadata)
        ));
        assert!(matches!(
            validate_image(&encode_luma(1080, 16_000, ImageFormat::Png)),
            Err(ProfileError::InvalidMetadata)
        ));

        for format in [ImageFormat::Jpeg, ImageFormat::Png] {
            let mut truncated = encode_rgb(16, 16, format);
            truncated.truncate(truncated.len() - 2);
            assert!(matches!(
                validate_image(&truncated),
                Err(ProfileError::InvalidMetadata)
            ));
        }
    }
}
