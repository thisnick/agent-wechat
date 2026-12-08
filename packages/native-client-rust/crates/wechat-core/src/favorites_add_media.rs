//! The files of a picture or video added to Favorites.
//!
//! The official client uploads a message's picture or video, and its
//! thumbnail, from its own local copies to the Favorites CDN storage before it
//! sends the add. Here the verified copies come from this daemon's media
//! store, downloaded through the message's media jobs when they are not cached
//! yet, as a forward gets them; the thumbnail is the one the message carries,
//! uploaded unchanged. These are read before the add's step, without the
//! account lock, and only when the add will be a new favorite.
//!
//! Within the step, the files are first looked up on the Favorites CDN
//! (CGI 8756); a file found there is not uploaded. Each other file is
//! encrypted with its own random key and uploaded. A failed upload stops the
//! add before anything is stored or added. Without a thumbnail, the add is
//! sent without one, as the official client sends it.
//!
//! The official client asks the server to copy media it has no local copy of
//! (CGI 14477 and 17409); that path is not used here.
use super::*;
use std::io::Read;
use wechat_protocol::favorites::{
    favorite_file_key, FavoriteCdnFile, FavoriteFastUploadCheck, FavoriteFastUploadResult,
    FavoriteFileDigest, FavoriteFileType, FavoriteMediaContent, FavoriteMessageContent,
    PreparedFavoriteUpload, FAVORITE_UPLOAD_LIMIT,
};

/// The bytes of a picture's or video's files.
pub(super) struct FavoriteMediaBytes {
    data: Vec<u8>,
    thumb: Option<Vec<u8>>,
}

/// A picture's or video's content, with its CDN file type; None for other
/// content.
fn media_content(
    content: &mut FavoriteMessageContent,
) -> Option<(&mut FavoriteMediaContent, FavoriteFileType)> {
    match content {
        FavoriteMessageContent::Image(media) => Some((media, FavoriteFileType::Image)),
        FavoriteMessageContent::Video(media) => Some((media, FavoriteFileType::Video)),
        _ => None,
    }
}

/// A video message's length in whole seconds (`<videomsg playlength>`), or 0.
pub(super) fn video_seconds(content: &str) -> u32 {
    let Ok(doc) = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    ) else {
        return 0;
    };
    doc.descendants()
        .find(|node| node.has_tag_name("videomsg"))
        .and_then(|node| node.attribute("playlength"))
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0)
}

impl Core {
    /// The files of the picture or video message `message_id`, when adding
    /// it will make a new favorite. None for other messages, and for one a
    /// favorite already holds or an earlier add is still sending, which need
    /// no upload.
    pub(super) async fn favorite_media_bytes(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<Option<FavoriteMediaBytes>> {
        let core = self.clone();
        let (owned, id) = (account.to_owned(), message_id.to_owned());
        let needed = blocking(move || {
            let own = core.account_state(&owned)?.own_username.clone();
            let mut draft = core.favorite_draft(&owned, &id, &own)?;
            if media_content(&mut draft.item.content).is_none() {
                return Ok(false);
            }
            let rows = core
                .profile_reader(&owned)?
                .favorite_source_rows(&draft.source_id)?;
            Ok(rows.is_empty())
        })
        .await?;
        if !needed {
            return Ok(None);
        }
        let cancel = AtomicBool::new(false);
        let limit = FAVORITE_UPLOAD_LIMIT as u64;
        let data = self
            .resolve_source_media_asset(account, message_id, &cancel, Some(limit))
            .await
            .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
        // Without a thumbnail the add goes without one.
        let thumb = self
            .resolve_source_thumbnail(account, message_id, &cancel, limit)
            .await
            .ok()
            .flatten();
        let core = self.clone();
        let account = account.to_owned();
        blocking(move || {
            let data = core
                .favorite_asset_bytes(&account, &data.id)
                .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
            let thumb = thumb.and_then(|thumb| core.favorite_asset_bytes(&account, &thumb.id).ok());
            Ok(Some(FavoriteMediaBytes { data, thumb }))
        })
        .await
    }

    /// The verified bytes of a cached attachment, up to the upload limit.
    fn favorite_asset_bytes(&self, account: &str, asset_id: &str) -> Result<Vec<u8>> {
        let stream = self.media_content_stream(account, asset_id, |_, _| None)?;
        let mut bytes = Vec::new();
        stream
            .body
            .take(FAVORITE_UPLOAD_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= FAVORITE_UPLOAD_LIMIT,
            codes::FAVORITE_MEDIA_UNAVAILABLE
        );
        Ok(bytes)
    }

    /// Put a picture's or video's files on the Favorites CDN and name them in
    /// its data item, within the add's step: look them up first, then upload
    /// the ones not found. Text, links and locations have nothing to upload.
    pub(super) fn attach_favorite_media(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        item: &mut FavoriteChatItem,
        bytes: Option<FavoriteMediaBytes>,
    ) -> Result<()> {
        let source_type = item.source.source_type().code();
        let source_id = item.source.source_id();
        let Some((media, file_type)) = media_content(&mut item.content) else {
            return Ok(());
        };
        let bytes = bytes.context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
        let thumb = bytes
            .thumb
            .as_deref()
            .and_then(|thumb| Some((thumb, FavoriteFileDigest::of(thumb).ok()?)));
        let mut files = vec![(
            "0",
            bytes.data.as_slice(),
            FavoriteFileDigest::of(&bytes.data)?,
        )];
        files.extend(thumb.map(|(thumb, digest)| ("1", thumb, digest)));
        let checks: Vec<_> = files
            .iter()
            .map(|(suffix, _, digest)| FavoriteFastUploadCheck {
                data_id: format!("{}{suffix}", media.data_id),
                digest: digest.clone(),
                source_type,
                source_id: source_id.clone(),
            })
            .collect();
        // A failed check only means every file is uploaded.
        let found = match call.fetch(self, account, |state| {
            self.account_upstream(account)?
                .favorites_check_fast_upload(state, &checks)
        })? {
            Ok(found) => found,
            Err(error) if authentication_required(&error) => return Err(error),
            Err(_) => vec![],
        };
        for ((suffix, raw, digest), check) in files.into_iter().zip(&checks) {
            let thumbnail = suffix == "1";
            let file = match found_file(&found, check) {
                Some(file) => file,
                None => {
                    let key = favorite_file_key(&media.data_id, &digest.full_md5, thumbnail);
                    let prepared = PreparedFavoriteUpload::prepare(raw, file_type, &key)?;
                    call.fetch(self, account, |state| {
                        self.account_upstream(account)?
                            .favorites_upload(state, &prepared)
                    })?
                    .context(codes::FAVORITE_MEDIA_UPLOAD_FAILED)?
                }
            };
            if thumbnail {
                media.thumb = Some(file);
            } else {
                media.data = Some(file);
            }
        }
        Ok(())
    }
}

/// The CDN file the fast-upload check found for `check`, if any.
fn found_file(
    found: &[FavoriteFastUploadResult],
    check: &FavoriteFastUploadCheck,
) -> Option<FavoriteCdnFile> {
    found
        .iter()
        .find(|result| result.data_id == check.data_id && result.found())
        .map(|result| FavoriteCdnFile {
            url: result.file_id.clone(),
            key: result.aes_key.clone(),
            digest: check.digest.clone(),
        })
}
