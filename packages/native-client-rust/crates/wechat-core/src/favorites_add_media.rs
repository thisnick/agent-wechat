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
use crate::media::plain::PlainFile;
use std::io::Read;
use wechat_profile::FavoriteSourceRow;
use wechat_protocol::favorites::{
    favorite_file_key, stored_favorite_media, FavoriteCdnFile, FavoriteFastUploadCheck,
    FavoriteFastUploadResult, FavoriteFileDigest, FavoriteFileType, FavoriteMediaContent,
    FavoriteStoredMedia, PreparedFavoriteSource, FAVORITE_V4_THRESHOLD, NOTE_FILE_SIZE_LIMIT,
};

/// The streaming main file, precomputed digests and optional thumbnail of a
/// picture or video message being added to Favorites.
pub(super) struct FavoriteMediaBytes {
    data: PlainFile,
    digest: FavoriteFileDigest,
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
pub(in crate::runtime::favorites) fn video_seconds(content: &str) -> u32 {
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
    /// it will upload them: for a new favorite, or a pending one whose files
    /// the server did not find. None otherwise.
    pub(super) async fn favorite_media_bytes(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<Option<FavoriteMediaBytes>> {
        // Outside the account lock: read in a read view, which the daemon's
        // own writes don't disturb.
        let (owned, id) = (account.to_owned(), message_id.to_owned());
        let needed = self
            .read(account, move |core| {
                let own = core.account_state(&owned)?.own_username.clone();
                let mut draft = core.favorite_draft(&owned, &id, &own)?;
                let super::AddItem::Chat(item) = &mut draft.item else {
                    return Ok(false);
                };
                if media_content(&mut item.content).is_none() {
                    return Ok(false);
                }
                let rows = core
                    .profile_reader_owned(&owned)?
                    .favorite_source_rows(&draft.source_id)?;
                Ok(match rows.first() {
                    None => true,
                    Some(row) => stored_for_upload(row).is_some(),
                })
            })
            .await?;
        if !needed {
            return Ok(None);
        }
        self.check_chat_favorite_asset_sizes(account, message_id)
            .await?;
        let cancel = AtomicBool::new(false);
        let data = self
            .resolve_source_media_asset(account, message_id, &cancel, Some(NOTE_FILE_SIZE_LIMIT))
            .await
            .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
        // Without a thumbnail the add goes without one.
        let thumb = self
            .resolve_source_thumbnail(account, message_id, &cancel, FAVORITE_V4_THRESHOLD as u64)
            .await
            .ok()
            .flatten();
        let core = self.clone();
        let account = account.to_owned();
        blocking(move || {
            let (_, data) = core.favorite_asset_file(&account, &data.id, NOTE_FILE_SIZE_LIMIT)?;
            let digest = data.favorite_digest()?;
            let thumb = thumb.and_then(|thumb| core.favorite_thumb_bytes(&account, &thumb.id).ok());
            Ok(Some(FavoriteMediaBytes {
                data,
                digest,
                thumb,
            }))
        })
        .await
    }

    /// The verified bytes of a cached thumbnail, up to the single-request
    /// upload threshold.
    fn favorite_thumb_bytes(&self, account: &str, asset_id: &str) -> Result<Vec<u8>> {
        let stream = self.media_content_stream(account, asset_id, |_, _| None)?;
        let mut bytes = Vec::new();
        stream
            .body
            .take(FAVORITE_V4_THRESHOLD as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= FAVORITE_V4_THRESHOLD,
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
        enum ChatUploadTarget {
            Data,
            Thumb,
        }
        // Files already on the CDN are kept; the main file is required.
        let mut files = vec![];
        if media.data.is_none() {
            let digest = bytes
                .as_ref()
                .map(|bytes| bytes.digest.clone())
                .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
            files.push(("0", ChatUploadTarget::Data, digest));
        }
        let thumb = bytes.as_ref().and_then(|bytes| bytes.thumb.as_deref());
        if let Some(thumb) = thumb.filter(|_| media.thumb.is_none()) {
            if let Ok(digest) = FavoriteFileDigest::of(thumb) {
                files.push(("1", ChatUploadTarget::Thumb, digest));
            }
        }
        if files.is_empty() {
            return Ok(());
        }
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
        for ((suffix, target, digest), check) in files.into_iter().zip(&checks) {
            let thumbnail = suffix == "1";
            let file = match found_file(&found, check) {
                Some(file) => file,
                None => {
                    let key = favorite_file_key(&media.data_id, &digest.full_md5, thumbnail);
                    let prepared = match target {
                        ChatUploadTarget::Data => {
                            let data_file = bytes
                                .as_ref()
                                .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?
                                .data
                                .open()
                                .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
                            PreparedFavoriteSource::from_file(
                                data_file,
                                digest.clone(),
                                file_type,
                                &key,
                            )?
                        }
                        ChatUploadTarget::Thumb => {
                            let raw = thumb.context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
                            PreparedFavoriteSource::from_bytes(raw, file_type, &key)?
                        }
                    };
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

/// A pending row's picture or video whose files must go up again before the
/// add is repeated: its main file is missing, or the server refused the add
/// for files it did not find. None for every other row.
pub(super) fn stored_for_upload(row: &FavoriteSourceRow) -> Option<FavoriteStoredMedia> {
    if row.id != 0 {
        return None;
    }
    let stored = stored_favorite_media(&row.content)?;
    let (FavoriteMessageContent::Image(media) | FavoriteMessageContent::Video(media)) =
        &stored.content
    else {
        return None;
    };
    let refused = row.upload_error_code == i64::from(ADD_MISSING_FILES);
    (media.data.is_none() || (refused && media.thumb.is_none())).then_some(stored)
}

impl Core {
    /// After an add refused for CDN files the server did not find, forget
    /// those files in the row's XML (all of them when the reply named none),
    /// as the official client does, so the next add uploads them again and
    /// repeats the add with the same client ID.
    pub(super) fn forget_missing_files(
        &self,
        account: &str,
        local_id: i64,
        source: FavoriteMessageSource,
        request: &FavoriteAddRequest,
        reply: &FavoriteAddReply,
    ) -> Result<()> {
        let Some(mut stored) = stored_favorite_media(&request.xml) else {
            return Ok(());
        };
        if let FavoriteMessageContent::Image(media) | FavoriteMessageContent::Video(media) =
            &mut stored.content
        {
            media.clear_files(&reply.failed_file_ids);
        }
        let item = FavoriteChatItem {
            source,
            content: stored.content,
            created_at: stored.created_at,
        };
        // A picture without its main file has no XML to send; the row keeps
        // it out of its content until the files are uploaded again.
        let xml = match item.xml() {
            Ok(xml) => xml,
            Err(_) => without_files(&item)?,
        };
        let (location, keys) = self.profile_location_keys(account)?;
        wechat_profile::apply_favorite_pending_content(
            &location,
            &keys,
            local_id,
            &xml,
            &self.write_options(account, ADD_INTENT)?,
        )?;
        Ok(())
    }
}

/// The XML of a picture or video whose main file is not on the CDN, kept
/// only in the pending row: the item with a placeholder main file that names
/// no CDN file, read back as missing.
fn without_files(item: &FavoriteChatItem) -> Result<String> {
    let mut item = item.clone();
    if let FavoriteMessageContent::Image(media) | FavoriteMessageContent::Video(media) =
        &mut item.content
    {
        media.data = Some(FavoriteCdnFile {
            url: String::new(),
            key: String::new(),
            digest: FavoriteFileDigest {
                head256md5: String::new(),
                full_md5: String::new(),
                size: 0,
            },
        });
    }
    item.xml()
}

/// The CDN file the fast-upload check found for `check`, if any.
pub(in crate::runtime::favorites) fn found_file(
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

/// The fields of a shared link (application message type 5) the official
/// client copies into a favorite, as the message gives them. None for another
/// kind of application message.
pub(super) fn shared_link(content: &str) -> Option<FavoriteLinkContent> {
    if content.len() > MAX_APP_XML {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 8192,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    let app = if root.has_tag_name("appmsg") {
        root
    } else if root.has_tag_name("msg") {
        crate::quotes::child(root, "appmsg")?
    } else {
        return None;
    };
    let field = |name: &str| {
        crate::quotes::child(app, name)
            .and_then(crate::quotes::leaf)
            .unwrap_or_default()
    };
    if field("type").trim().parse::<i32>().ok()? != crate::app_subtypes::LINK {
        return None;
    }
    Some(FavoriteLinkContent {
        app_id: app.attribute("appid").unwrap_or_default().to_owned(),
        url: field("url"),
        title: field("title"),
        description: field("des"),
        thumb_url: field("thumburl"),
        source_username: field("sourceusername"),
        source_display_name: field("sourcedisplayname"),
        data_id: favorite_data_id(now_ms(), uuid::Uuid::new_v4().as_u128() as u32),
    })
}
