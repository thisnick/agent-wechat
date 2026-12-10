//! Descriptors, file-type routing and CDN status classification for Favorites
//! CDN downloads (`/downloadstorage` and `/downloadstoragev4`).
//!
//! Favorites attachments are encrypted with per-item AES-128-ECB keys kept only
//! in `<favitem>` XML (`cdn_datakey` / `cdn_thumbkey`); keys are never sent on
//! the wire. Pictures, files, note bodies and thumbnails use `filetype = 10001`
//! on `/downloadstorage` up to [`super::FAVORITE_V4_THRESHOLD`] (25 MiB) and
//! `filetype = 10007` on `/downloadstoragev4` above 25 MiB (thumbnails always
//! stay on `10001`). Full videos use `filetype = 10002` and full sights (short
//! videos) use `filetype = 6` on `/downloadstorage`, including above 25 MiB.
use super::FAVORITE_V4_THRESHOLD;
use crate::media::{MediaQuality, MAX_LARGE_FILE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::Zeroize;

/// CDN `filetype` for Favorites short videos (sights, `datatype = 15`),
/// including above [`super::FAVORITE_V4_THRESHOLD`] (25 MiB).
pub const FAVORITE_DOWNLOAD_FILETYPE_SIGHT: u32 = 6;
/// CDN `filetype` for Favorites pictures, files, note bodies and thumbnails up
/// to [`super::FAVORITE_V4_THRESHOLD`] (25 MiB).
pub const FAVORITE_DOWNLOAD_FILETYPE_DATA: u32 = 10001;
/// CDN `filetype` for Favorites full videos (including above 25 MiB).
pub const FAVORITE_DOWNLOAD_FILETYPE_VIDEO: u32 = 10002;
/// CDN `filetype` for Favorites non-video, non-sight objects above
/// [`super::FAVORITE_V4_THRESHOLD`] (25 MiB), served on `/downloadstoragev4`.
pub const FAVORITE_DOWNLOAD_FILETYPE_V4: u32 = 10007;

/// Ciphertext range step for `/downloadstorage` below 25 MiB (256 KiB).
pub(crate) const FAVORITE_DOWNLOAD_CHUNK_STORAGE: usize = 256 * 1024;
/// Ciphertext range step for `/downloadstoragev4` or objects of at least 25 MiB
/// (512 KiB).
pub(crate) const FAVORITE_DOWNLOAD_CHUNK_LARGE: usize = 512 * 1024;

/// CDN service codes that permanently mean a Favorites attachment is expired,
/// missing or forbidden on the server. They are never retried and have no
/// fallback CGI.
pub const FAVORITE_MEDIA_EXPIRED_CODES: [i64; 5] = [-5103059, -5103017, -5103087, -6101, -352];

/// True when `code` is one of [`FAVORITE_MEDIA_EXPIRED_CODES`].
pub fn is_favorite_media_expired_code(code: i64) -> bool {
    FAVORITE_MEDIA_EXPIRED_CODES.contains(&code)
}

/// True when a non-zero Favorites CDN `retcode` is a transient server or
/// overload error that may succeed on retry.
pub fn is_favorite_media_retryable_code(code: i64) -> bool {
    matches!(
        code,
        -5202163
            | -5202157
            | -5202156
            | -5103217
            | -5103216
            | -5103215
            | -5103211
            | -5103205
            | -5103202
            | -5103179
            | -5103011
            | -5103009
            | -5102902
            | -12009
    )
}

/// The `filekey` of a Favorites note body (`WeNoteHtmlFile`), as the official
/// client forms it: lowercase hex MD5 of `data_id + full_md5 + "_data"` for
/// HTML bodies, or `data_id + full_md5 + "_data_md"` when `markdown` is true.
pub fn favorite_note_body_file_key(data_id: &str, full_md5: &str, markdown: bool) -> String {
    let suffix = if markdown { "_data_md" } else { "_data" };
    hex::encode(crate::crypto::md5(
        format!("{data_id}{full_md5}{suffix}").as_bytes(),
    ))
}

/// Which kind of Favorites attachment a [`FavoriteDownloadDescriptor`] fetches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteDownloadKind {
    /// A picture (`datatype = 2`).
    Image,
    /// A video (`datatype = 4`).
    Video,
    /// A short video (sight, `datatype = 15`).
    Sight,
    /// A file (`datatype = 8`).
    File,
    /// A note body (`datatype = 8`, `htmlid = "WeNoteHtmlFile"`).
    NoteBody,
}

/// Descriptor for one Favorites CDN download.
///
/// Secret fields (`file_id`, `aes_key`) are redacted in [`fmt::Debug`] and
/// zeroized on drop.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteDownloadDescriptor {
    /// CDN object identifier from `<cdn_dataurl>` or `<cdn_thumburl>`.
    pub file_id: String,
    /// 16-byte AES-128-ECB key decoded from `<cdn_datakey>` or `<cdn_thumbkey>`.
    pub aes_key: Vec<u8>,
    /// Correlation key (`filekey`), formed with [`super::favorite_file_key`] or
    /// [`favorite_note_body_file_key`].
    pub file_key: String,
    /// Attachment kind from the `<dataitem>` element.
    pub kind: FavoriteDownloadKind,
    /// True when fetching the thumbnail copy rather than the main data copy.
    pub thumbnail: bool,
    /// Advertised plaintext size in bytes (`<fullsize>` or `<thumbfullsize>`),
    /// checked strictly against the decrypted output when present.
    pub expected_bytes: Option<u64>,
    /// Advertised lowercase hex MD5 of the plaintext (`<fullmd5>` or
    /// `<thumbfullmd5>`), checked strictly against the decrypted output when
    /// present.
    pub expected_md5: Option<String>,
}

impl Drop for FavoriteDownloadDescriptor {
    fn drop(&mut self) {
        self.aes_key.zeroize();
        self.file_id.zeroize();
    }
}

impl fmt::Debug for FavoriteDownloadDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FavoriteDownloadDescriptor")
            .field("kind", &self.kind)
            .field("thumbnail", &self.thumbnail)
            .field("expected_bytes", &self.expected_bytes)
            .field("has_expected_md5", &self.expected_md5.is_some())
            .field("metadata", &"[redacted]")
            .finish()
    }
}

impl FavoriteDownloadDescriptor {
    /// True when this download routes to `/downloadstoragev4` (`filetype = 10007`):
    /// non-thumbnail, non-video, non-sight objects whose advertised plaintext
    /// size exceeds [`FAVORITE_V4_THRESHOLD`] (25 MiB).
    pub fn uses_v4(&self) -> bool {
        !self.thumbnail
            && !matches!(
                self.kind,
                FavoriteDownloadKind::Video | FavoriteDownloadKind::Sight
            )
            && self
                .expected_bytes
                .is_some_and(|size| size > FAVORITE_V4_THRESHOLD as u64)
    }

    /// CDN HTTP path for this download: `"/downloadstorage"` or
    /// `"/downloadstoragev4"`.
    pub fn route_path(&self) -> &'static str {
        if self.uses_v4() {
            "/downloadstoragev4"
        } else {
            "/downloadstorage"
        }
    }

    /// Wire `filetype` for this download: `10001` for thumbnails and non-video,
    /// non-sight objects up to 25 MiB, `10002` for full videos (including over
    /// 25 MiB), `6` for full sights (including over 25 MiB), and `10007` for
    /// non-video, non-sight objects over 25 MiB.
    pub fn filetype(&self) -> u32 {
        if self.thumbnail {
            FAVORITE_DOWNLOAD_FILETYPE_DATA
        } else if self.kind == FavoriteDownloadKind::Video {
            FAVORITE_DOWNLOAD_FILETYPE_VIDEO
        } else if self.kind == FavoriteDownloadKind::Sight {
            FAVORITE_DOWNLOAD_FILETYPE_SIGHT
        } else if self.uses_v4() {
            FAVORITE_DOWNLOAD_FILETYPE_V4
        } else {
            FAVORITE_DOWNLOAD_FILETYPE_DATA
        }
    }

    /// Ciphertext byte range step for this download: 512 KiB for v4 or objects
    /// of at least 25 MiB, and 256 KiB otherwise.
    pub fn chunk_bytes(&self) -> usize {
        if self.uses_v4()
            || self
                .expected_bytes
                .is_some_and(|size| size >= FAVORITE_V4_THRESHOLD as u64)
        {
            FAVORITE_DOWNLOAD_CHUNK_LARGE
        } else {
            FAVORITE_DOWNLOAD_CHUNK_STORAGE
        }
    }

    pub(crate) fn receipt_quality(&self) -> MediaQuality {
        if self.thumbnail {
            MediaQuality::Thumbnail
        } else if self.uses_v4() {
            MediaQuality::LargeFile
        } else {
            match self.kind {
                FavoriteDownloadKind::Image => MediaQuality::Original,
                FavoriteDownloadKind::Video | FavoriteDownloadKind::Sight => MediaQuality::Video,
                FavoriteDownloadKind::File | FavoriteDownloadKind::NoteBody => MediaQuality::File,
            }
        }
    }

    /// Check that every descriptor field is well-formed and within size bounds
    /// before any network I/O begins.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.file_id.is_empty()
                && self.file_id.len() <= 8192
                && !self.file_id.chars().any(char::is_control)
                && self.aes_key.len() == 16
                && !self.file_key.is_empty()
                && self.file_key.len() <= 1024
                && !self.file_key.chars().any(char::is_control),
            "Invalid favorite download descriptor"
        );
        ensure!(
            self.expected_bytes
                .is_none_or(|size| size > 0 && size <= MAX_LARGE_FILE_BYTES as u64),
            "Advertised media size outside limit"
        );
        ensure!(
            self.expected_md5
                .as_ref()
                .is_none_or(|md5| md5.len() == 32 && md5.bytes().all(|b| b.is_ascii_hexdigit())),
            "Invalid advertised media checksum"
        );
        Ok(())
    }
}
