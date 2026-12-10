//! Shared posts: links, Official Account articles, Channels posts and live
//! streams, LiteApp pages and Favorites notes, as the official Linux
//! 4.1.13.26 client shares them to Moments.
//!
//! Each is checked at admission by building its post XML with placeholder
//! covers, so a request the post step would refuse is refused first. A cover
//! is uploaded as a photo, as the official client uploads the cover it
//! downloads: from a caller's upload, or from an image address fetched over
//! HTTPS from a public host (an `http://` address is fetched as `https://`;
//! nothing is fetched over plain HTTP).
use super::UploadedItem;
use crate::moments_post_card_types::{MomentChannelsMedia, MomentCover, MomentNoteItem};
use crate::moments_post_types::{MomentContent, MomentPostRequest};
use anyhow::{ensure, Result};
use wechat_error::codes;
use wechat_protocol::moments::{
    post_timeline_object, PostChannelsLive, PostChannelsMedia, PostChannelsVideo, PostContent,
    PostLink, PostLiteApp, PostMedia, PostNote, PostNoteItem, PostObject, PostPhotoArticle,
    PostVisibility,
};

const MAX_SOURCE_ID_BYTES: usize = 128;

fn text(value: &Option<String>) -> String {
    value.clone().unwrap_or_default()
}

fn number<T: ToString>(value: Option<T>) -> String {
    value.map(|n| n.to_string()).unwrap_or_default()
}

/// The `https://` address a cover is fetched from.
pub(super) fn cover_address(url: &str) -> Result<String> {
    let https = match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_owned(),
    };
    ensure!(
        https.starts_with("https://")
            && wechat_protocol::media::validate_link_thumbnail_url(&https).is_ok(),
        codes::INVALID_MOMENT_COVER_URL
    );
    Ok(https)
}

fn check_cover(cover: &MomentCover) -> Result<()> {
    match (&cover.source, &cover.url) {
        (Some(source), None) => ensure!(
            !source.is_empty()
                && source.len() <= MAX_SOURCE_ID_BYTES
                && !source.chars().any(char::is_control),
            codes::INVALID_MOMENT_POST
        ),
        (None, Some(url)) => {
            cover_address(url)?;
        }
        _ => return Err(anyhow::anyhow!(codes::INVALID_MOMENT_POST)),
    }
    Ok(())
}

/// Check a shared post before it is admitted: each cover named once, by an
/// upload or a fetchable address, and the post XML buildable.
pub(super) fn validate(request: &MomentPostRequest) -> Result<()> {
    let covers = request.content.covers();
    covers.iter().copied().try_for_each(check_cover)?;
    let placeholder = PostMedia::new(
        "https://placeholder.invalid/0".into(),
        "https://placeholder.invalid/150".into(),
        String::new(),
        (1, 1),
        1,
    );
    let uploads: Vec<UploadedItem> = covers
        .iter()
        .map(|_| UploadedItem::from_media(&placeholder))
        .collect();
    let Some(content) = content(request, &uploads) else {
        return Ok(());
    };
    let object = PostObject::new(
        "wxid_placeholder".into(),
        0,
        request.content.text().to_owned(),
        content,
    );
    post_timeline_object(&object, &PostVisibility::Everyone)
        .map(|_| ())
        .map_err(|_| anyhow::anyhow!(codes::INVALID_MOMENT_POST))
}

fn link(
    title: &str,
    url: &str,
    (source_username, source_nickname): (&str, &str),
    brand: Option<u32>,
    app_id: &Option<String>,
) -> PostLink {
    let mut link = PostLink::new(title.to_owned(), url.to_owned());
    link.source_username = source_username.to_owned();
    link.source_nickname = source_nickname.to_owned();
    link.brand_contact_type = brand.unwrap_or_default();
    link.app_id = text(app_id);
    link
}

fn channels_media(item: &MomentChannelsMedia) -> PostChannelsMedia {
    let mut media = PostChannelsMedia::new();
    media.media_type = number(item.media_type);
    media.url = text(&item.url);
    media.thumb_url = text(&item.thumb_url);
    media.width = number(item.width);
    media.height = number(item.height);
    media.cover_url = text(&item.cover_url);
    media.full_cover_url = text(&item.full_cover_url);
    media.video_play_duration = number(item.duration);
    media
}

fn note_item(item: &MomentNoteItem) -> PostNoteItem {
    let mut note = PostNoteItem::new(item.data_type);
    note.data_id = text(&item.data_id);
    note.data_source_id = text(&item.data_source_id);
    note.html_id = text(&item.html_id);
    note.fields = item
        .fields
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    note
}

/// The post content of a shared post with its finished cover uploads, in
/// cover order; `None` for text, photos and video.
pub(super) fn content(
    request: &MomentPostRequest,
    uploads: &[UploadedItem],
) -> Option<PostContent> {
    let mut covers = uploads.iter().map(UploadedItem::media);
    let mut cover = |given: &Option<MomentCover>| given.as_ref().and_then(|_| covers.next());
    Some(match &request.content {
        MomentContent::Text { .. } | MomentContent::Images { .. } | MomentContent::Video { .. } => {
            return None
        }
        MomentContent::Link {
            title,
            url,
            cover: given,
            app_id,
            ..
        } => {
            let mut post = link(title, url, ("", ""), None, app_id);
            post.cover = cover(given);
            PostContent::Link(post)
        }
        MomentContent::Article {
            title,
            url,
            account,
            account_name,
            brand_type,
            cover: given,
            photo_set,
            app_id,
            ..
        } => {
            let source = (
                account.as_deref().unwrap_or_default(),
                account_name.as_deref().unwrap_or_default(),
            );
            let mut post = link(title, url, source, *brand_type, app_id);
            post.cover = cover(given);
            match photo_set {
                None => PostContent::Link(post),
                Some(set) => PostContent::PhotoArticle(PostPhotoArticle::new(
                    post,
                    covers.next().unwrap_or_default(),
                    set.count,
                )),
            }
        }
        MomentContent::ChannelsVideo {
            object_id,
            object_nonce_id,
            feed_type,
            nickname,
            avatar,
            description,
            media_count,
            live_id,
            username,
            biz_username,
            auth_icon_type,
            auth_icon_url,
            media,
            ..
        } => {
            let mut feed = PostChannelsVideo::new(object_id.clone(), object_nonce_id.clone());
            feed.feed_type = number(*feed_type);
            feed.nickname = text(nickname);
            feed.avatar = text(avatar);
            feed.desc = text(description);
            feed.media_count = number(*media_count);
            feed.live_id = text(live_id);
            feed.username = text(username);
            feed.biz_username = text(biz_username);
            feed.auth_icon_type = auth_icon_type.unwrap_or_default();
            feed.auth_icon_url = text(auth_icon_url);
            feed.media = media.iter().map(channels_media).collect();
            PostContent::ChannelsVideo(feed)
        }
        MomentContent::ChannelsLive {
            live_id,
            username,
            object_id,
            nonce_id,
            cover_url,
            nickname,
            head_url,
            description,
            live_status,
            auth_icon_url,
            width,
            height,
            ..
        } => {
            let mut live = PostChannelsLive::new(
                live_id.clone(),
                username.clone(),
                object_id.clone(),
                nonce_id.clone(),
            );
            live.cover_url = text(cover_url);
            live.nickname = text(nickname);
            live.head_url = text(head_url);
            live.desc = text(description);
            live.live_status = number(*live_status);
            live.auth_icon_url = text(auth_icon_url);
            live.width = width.unwrap_or_default();
            live.height = height.unwrap_or_default();
            PostContent::ChannelsLive(live)
        }
        MomentContent::LiteApp {
            title,
            url,
            lite_app_id,
            path,
            query,
            lite_app_source,
            min_version,
            app_id,
            cover: given,
            ..
        } => {
            let mut lite = PostLiteApp::new(title.clone(), lite_app_id.clone());
            lite.url = text(url);
            lite.path = text(path);
            lite.query = text(query);
            lite.source = text(lite_app_source);
            lite.min_version = text(min_version);
            lite.app_id = text(app_id);
            lite.cover = cover(given);
            PostContent::LiteApp(lite)
        }
        MomentContent::Note {
            title,
            favorite_id,
            items,
            author,
            editor,
            edit_time,
            edit_user,
            cover: given,
            ..
        } => {
            let mut note = PostNote::new(
                title.clone(),
                *favorite_id,
                items.iter().map(note_item).collect(),
            );
            note.author = text(author);
            note.editor = text(editor);
            note.edit_time = edit_time.unwrap_or_default();
            note.edit_user = text(edit_user);
            note.cover = cover(given);
            PostContent::Note(note)
        }
    })
}
