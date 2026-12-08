//! The profile's Moments media cache.
//!
//! The official client keeps each post's photos and videos under
//! `cache/<YYYY-MM>/Sns/{Img,Video}/<md5[0..2]>/<md5[2..32]>`, where the month
//! is the post's creation month in local time and the MD5 is of
//! `"<post ID>_<media ID>_<kind>"`. Photos and thumbnails are stored as V2
//! `.dat` files encrypted with the account's image key; videos are plain MP4
//! files with an `.mp4` extension.
use super::MomentPost;
use crate::{
    CachedBytes, DatLayout, KeyFile, ProfileError, ProfileLocation, ProfileReader, Result,
};
use md5::{Digest, Md5};
use sha2::Sha256;

/// Largest photo or thumbnail cached.
pub const MAX_MOMENT_IMAGE_BYTES: usize = 64 * 1024 * 1024;
/// Largest video cached.
pub const MAX_MOMENT_VIDEO_BYTES: usize = 512 * 1024 * 1024;

/// Which file of a post's media item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MomentMediaVariant {
    /// The first thumbnail (cache kind 1).
    Thumb,
    /// The full photo (cache kind 2).
    Full,
    /// The video (cache kind 3).
    Video,
}

impl MomentMediaVariant {
    /// The kind number in the cache file name.
    pub fn kind(self) -> u32 {
        match self {
            Self::Thumb => 1,
            Self::Full => 2,
            Self::Video => 3,
        }
    }
    fn is_video(self) -> bool {
        self == Self::Video
    }
}

/// The cache file of one media item, relative to the account directory.
/// Fails when the post has no such item or the item has no ID.
pub fn moment_media_path(
    post: &MomentPost,
    index: usize,
    variant: MomentMediaVariant,
) -> Result<String> {
    let media = post.media.get(index).ok_or(ProfileError::NotCached)?;
    if media.id.is_empty() || media.id.len() > 128 || media.id.chars().any(char::is_control) {
        return Err(ProfileError::InvalidMetadata);
    }
    let name = format!("{}_{}_{}", post.id, media.id, variant.kind());
    let md5 = hex::encode(Md5::digest(name.as_bytes()));
    let month = month(post.create_time)?;
    let (folder, extension) = if variant.is_video() {
        ("Video", ".mp4")
    } else {
        ("Img", "")
    };
    Ok(format!(
        "cache/{month}/Sns/{folder}/{}/{}{extension}",
        &md5[..2],
        &md5[2..]
    ))
}

fn month(create_time: u32) -> Result<String> {
    use chrono::TimeZone;
    let time = chrono::Local
        .timestamp_opt(i64::from(create_time), 0)
        .single()
        .ok_or(ProfileError::InvalidMetadata)?;
    Ok(time.format("%Y-%m").to_string())
}

/// The V2 `.dat` layout the official client writes for a cached photo: the
/// first 1024 bytes (or fewer) AES-encrypted, then up to 1 MiB XORed.
fn image_layout(len: usize) -> DatLayout {
    let aes = len.min(1024);
    DatLayout {
        aes_plain_bytes: aes as u32,
        xor_bytes: (len - aes).min(1024 * 1024) as u32,
        control_byte: 1,
    }
}

fn limit(variant: MomentMediaVariant) -> usize {
    if variant.is_video() {
        MAX_MOMENT_VIDEO_BYTES
    } else {
        MAX_MOMENT_IMAGE_BYTES + 31
    }
}

/// Cache one downloaded media file in the profile. A photo or thumbnail is
/// written as a V2 `.dat` with the account's image key (refused without the
/// key); a video is written as it is. An existing file must already hold the
/// same bytes. Requires exclusive ownership and a durable intent.
pub fn apply_moment_media(
    location: &ProfileLocation,
    keys: &KeyFile,
    post: &MomentPost,
    index: usize,
    variant: MomentMediaVariant,
    plain: &[u8],
    options: &crate::WriteOptions,
) -> Result<()> {
    crate::projection::ownership(location, keys, options)?;
    let relative = moment_media_path(post, index, variant)?;
    if plain.is_empty() || plain.len() > limit(variant) {
        return Err(ProfileError::ResourceLimit);
    }
    let bytes = if variant.is_video() {
        plain.to_vec()
    } else {
        let key = keys
            .image_dat
            .as_ref()
            .ok_or(ProfileError::ImageKeyUnavailable)?;
        crate::encode_dat_v2(plain, key, Some(image_layout(plain.len())))?
    };
    crate::media::apply_checked_cache_file(location, &relative, &bytes, limit(variant))?;
    Ok(())
}

impl ProfileReader {
    /// Read one cached media file of a stored post: a photo's `.dat` is
    /// decrypted with the account's image key. [`ProfileError::NotCached`]
    /// when it is not cached.
    pub fn moment_media(
        &self,
        post: &MomentPost,
        index: usize,
        variant: MomentMediaVariant,
    ) -> Result<CachedBytes> {
        let relative = moment_media_path(post, index, variant)?;
        let stored = crate::media::read_cache(
            &self.snapshot.location.root,
            std::path::Path::new(&relative),
            limit(variant),
        )?;
        let (bytes, media_type) = if variant.is_video() {
            (stored, "video/mp4".to_owned())
        } else {
            let (plain, _) = self.decode_dat(&stored)?;
            let media_type = wechat_media::inspect_image(&plain)
                .map(|i| i.content_type)
                .map_err(|_| ProfileError::InvalidDat)?;
            (plain, media_type)
        };
        Ok(CachedBytes {
            media_type,
            sha256: hex::encode(Sha256::digest(&bytes)),
            bytes,
            source_database: "cache".into(),
            source_table: relative,
        })
    }
}
