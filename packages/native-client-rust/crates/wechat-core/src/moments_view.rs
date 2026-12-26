//! Turning stored Moments posts into API payloads, and server post objects
//! into the profile's input.
use crate::message_summary::ChannelsLiveStatus;
use crate::moments_types::*;
use wechat_profile::{
    MomentCard, MomentCardKind, MomentChannelsPost, MomentMediaFiles, MomentObject,
    MomentObjectComment, MomentObjectEmoji, MomentPost, ProfileReader, MOMENT_CONTENT_CHANNELS,
    MOMENT_CONTENT_CHANNELS_MEGA_VIDEO, MOMENT_CONTENT_LINK, MOMENT_CONTENT_PHOTOS,
    MOMENT_CONTENT_TEXT, MOMENT_CONTENT_VIDEO,
};
use wechat_protocol::moments::{SnsCommentInfo, SnsObject};

/// Copy a server post object field for field into the profile's input.
pub(crate) fn object_input(object: &SnsObject) -> MomentObject {
    let entries = |list: &[SnsCommentInfo]| list.iter().map(comment_input).collect::<Vec<_>>();
    MomentObject {
        id: object.id,
        nickname: object.nickname.clone(),
        create_time: object.create_time,
        object_desc: object.object_desc.clone(),
        like_flag: object.like_flag,
        likes: entries(&object.likes),
        comments: entries(&object.comments),
        with_users: entries(&object.with_users),
        ext_flag: object.ext_flag,
        no_change: object.no_change,
        group_ids: object.group_ids.clone(),
        is_not_rich_text: object.is_not_rich_text,
        black_list: object.black_list.clone(),
        group_users: object.group_users.clone(),
        predownload: object
            .predownload
            .as_ref()
            .map(|p| (p.percent, p.net_type, p.no_pre_download_range.clone())),
        black_contact_tags: object.black_contact_tags.clone(),
        group_contact_tags: object.group_contact_tags.clone(),
        guide_top: object.guide_top,
        is_top: object.is_top,
    }
}

fn comment_input(c: &SnsCommentInfo) -> MomentObjectComment {
    MomentObjectComment {
        username: c.username.clone(),
        nickname: c.nickname.clone(),
        source: c.source,
        kind: c.kind,
        content: c.content.clone(),
        create_time: c.create_time,
        comment_id: c.comment_id,
        reply_comment_id: c.reply_comment_id,
        reply_username: c.reply_username.clone(),
        is_not_rich_text: c.is_not_rich_text,
        reply_comment_id2: c.reply_comment_id2,
        comment_id2: c.comment_id2,
        delete_flag: c.delete_flag,
        comment_flag: c.comment_flag,
        emojis: c
            .emojis
            .iter()
            .map(|e| MomentObjectEmoji {
                md5: e.md5.clone(),
                info: e.info.clone(),
                width: e.width,
                height: e.height,
                size: e.size,
                desc: e.desc.clone(),
                ret: e.ret,
                expired_time: e.expired_time,
            })
            .collect(),
        emoji_count: c.emoji_count,
        content_type: c.content_type,
        image_count: c.image_count,
        images: c
            .images
            .iter()
            .map(|i| wechat_profile::MomentCommentImage {
                url: i.url.clone(),
                token: i.url_token.clone(),
                key: i.key.clone(),
                enc_idx: i.enc_idx.clone(),
                thumb_url: i.thumb_url.clone(),
                thumb_url_token: i.thumb_url_token.clone(),
                thumb_key: i.thumb_key.clone(),
                thumb_enc_idx: i.thumb_enc_idx.clone(),
                width: i.width,
                height: i.height,
                height_percentage: i.height_percentage,
                file_size: i.file_size,
                min_area: i.min_area,
                media_id: i.media_id.clone(),
                md5: i.md5.clone(),
            })
            .collect(),
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

/// An Official Account article address with only its public parameters, or
/// `None` for any other address. Adapted from the contributor's card parser.
fn public_article(value: &str) -> Option<String> {
    if value.len() > 8192 || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let mut url = url::Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str() != Some("mp.weixin.qq.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !(url.path() == "/s" || url.path().starts_with("/s/"))
    {
        return None;
    }
    const PUBLIC: &[&str] = &["__biz", "mid", "idx", "sn", "chksm", "scene", "srcid"];
    let query: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| PUBLIC.contains(&name.as_ref()))
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    url.set_fragment(None);
    url.set_scheme("https").ok()?;
    Some(url.into())
}

fn web_address(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| value.to_owned())
}

impl MomentShare {
    fn new(
        kind: MomentShareKind,
        title: String,
        source: Option<String>,
        url: Option<String>,
    ) -> Self {
        Self {
            kind,
            title,
            source,
            url,
            subtitle: None,
            album: None,
            audio_url: None,
            low_audio_url: None,
            cover_url: None,
            app_id: None,
            item_id: None,
            live_status: None,
        }
    }
}

pub(crate) fn channels_live_status(raw: &str) -> Option<ChannelsLiveStatus> {
    match raw.trim() {
        "" => None,
        "1" => Some(ChannelsLiveStatus::Live),
        "2" => Some(ChannelsLiveStatus::Ended),
        _ => Some(ChannelsLiveStatus::Unknown),
    }
}

/// The share kind of a card.
fn card_kind(kind: MomentCardKind) -> Option<MomentShareKind> {
    Some(match kind {
        MomentCardKind::Music => MomentShareKind::Music,
        MomentCardKind::TingListen => MomentShareKind::TingListen,
        MomentCardKind::TingCategory => MomentShareKind::TingCategory,
        MomentCardKind::ChannelsLive => MomentShareKind::ChannelsLive,
        MomentCardKind::MiniProgram => MomentShareKind::MiniProgram,
        MomentCardKind::LiteApp => MomentShareKind::LiteApp,
        MomentCardKind::Note => MomentShareKind::Note,
        // A card kind this build does not show.
        _ => return None,
    })
}

fn card_share(post: &MomentPost, card: &MomentCard) -> Option<MomentShare> {
    let kind = card_kind(card.kind)?;
    let title = if card.title.is_empty() {
        post.title.clone()
    } else {
        card.title.clone()
    };
    let url = web_address(&card.url);
    let mut share = MomentShare::new(kind, title, non_empty(&card.source), url);
    share.subtitle = non_empty(&card.subtitle);
    share.album = non_empty(&card.album);
    share.audio_url = web_address(&card.audio_url);
    share.low_audio_url = web_address(&card.low_audio_url);
    share.cover_url = web_address(&card.cover_url);
    share.app_id = non_empty(&card.app_id);
    share.item_id = non_empty(&card.item_id);
    share.live_status = channels_live_status(&card.live_status);
    Some(share)
}

pub(crate) fn share(post: &MomentPost, card: Option<&MomentCard>) -> Option<MomentShare> {
    if let Some(share) = card.and_then(|card| card_share(post, card)) {
        return Some(share);
    }
    if let Some(feed) = &post.finder_feed {
        let title = Some(feed.desc.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| post.title.clone());
        return Some(MomentShare::new(
            MomentShareKind::Channels,
            title,
            non_empty(&feed.nickname),
            None,
        ));
    }
    if let Some(url) = public_article(&post.content_url) {
        return Some(MomentShare::new(
            MomentShareKind::Article,
            post.title.clone(),
            non_empty(&post.source_nickname),
            Some(url),
        ));
    }
    (post.content_type == MOMENT_CONTENT_LINK).then(|| {
        MomentShare::new(
            MomentShareKind::Link,
            post.title.clone(),
            non_empty(&post.source_nickname),
            web_address(&post.content_url),
        )
    })
}

fn kind(post: &MomentPost, share: Option<&MomentShare>) -> MomentKind {
    let Some(share) = share else {
        return match post.content_type {
            MOMENT_CONTENT_PHOTOS => MomentKind::Images,
            MOMENT_CONTENT_VIDEO => MomentKind::Video,
            MOMENT_CONTENT_TEXT => MomentKind::Text,
            _ => MomentKind::Other,
        };
    };
    match share.kind {
        MomentShareKind::Channels => MomentKind::Channels,
        MomentShareKind::Article => MomentKind::Article,
        MomentShareKind::Link => MomentKind::Link,
        MomentShareKind::Music => MomentKind::Music,
        MomentShareKind::TingListen => MomentKind::TingListen,
        MomentShareKind::TingCategory => MomentKind::TingCategory,
        MomentShareKind::ChannelsLive => MomentKind::ChannelsLive,
        MomentShareKind::MiniProgram => MomentKind::MiniProgram,
        MomentShareKind::LiteApp => MomentKind::LiteApp,
        MomentShareKind::Note => MomentKind::Note,
    }
}

/// Which files of each post's media the official client downloads, by post
/// ID.
pub(crate) fn media_files<'a>(
    reader: &ProfileReader,
    posts: impl IntoIterator<Item = (u64, &'a MomentPost)>,
) -> wechat_profile::Result<std::collections::HashMap<u64, MomentMediaFiles>> {
    let posts: Vec<_> = posts.into_iter().collect();
    Ok(reader.moment_media_files(&posts)?.into_iter().collect())
}

/// The share cards of the posts that carry one, by post ID.
pub(crate) fn cards<'a>(
    reader: &ProfileReader,
    posts: impl IntoIterator<Item = (u64, &'a MomentPost)>,
) -> wechat_profile::Result<std::collections::HashMap<u64, MomentCard>> {
    let tids: Vec<u64> = posts
        .into_iter()
        .filter(|(_, post)| MomentCardKind::of_content_type(post.content_type).is_some())
        .map(|(tid, _)| tid)
        .collect();
    Ok(reader.moment_cards(&tids)?.into_iter().collect())
}

/// Which of these stored posts their authors pinned.
pub(crate) fn pinned(
    reader: &ProfileReader,
    own: Option<&str>,
    posts: &[u64],
) -> wechat_profile::Result<std::collections::HashSet<u64>> {
    Ok(reader.pinned_moments(own, posts)?.into_iter().collect())
}

/// Whether a post's `ContentObject` type is a shared Channels post (28 or 36).
pub(crate) fn is_channels_content_type(content_type: u32) -> bool {
    matches!(
        content_type,
        MOMENT_CONTENT_CHANNELS | MOMENT_CONTENT_CHANNELS_MEGA_VIDEO
    )
}

/// The Channels media metadata of the posts that carry any, by post ID.
pub(crate) fn channels_posts<'a>(
    reader: &ProfileReader,
    posts: impl IntoIterator<Item = (u64, &'a MomentPost)>,
) -> wechat_profile::Result<std::collections::HashMap<u64, MomentChannelsPost>> {
    let tids: Vec<u64> = posts
        .into_iter()
        .filter(|(_, post)| is_channels_content_type(post.content_type) && post.media.is_empty())
        .map(|(tid, _)| tid)
        .collect();
    Ok(reader.moment_channels_posts(&tids)?.into_iter().collect())
}

/// The IDs of the places the posts name, by post ID.
pub(crate) fn place_ids<'a>(
    reader: &ProfileReader,
    posts: impl IntoIterator<Item = (u64, &'a MomentPost)>,
) -> wechat_profile::Result<std::collections::HashMap<u64, String>> {
    let tids: Vec<u64> = posts
        .into_iter()
        .filter(|(_, post)| post.location.is_some())
        .map(|(tid, _)| tid)
        .collect();
    Ok(reader.moment_place_ids(&tids)?.into_iter().collect())
}

fn positive(value: u32) -> Option<u32> {
    (value > 0).then_some(value)
}

/// Some saved posts have latitude and longitude exchanged. That shows only
/// when the latitude is impossible and the pair is a valid position the other
/// way round, so only then are they put back in order.
fn in_order(saved: (Option<f64>, Option<f64>)) -> (Option<f64>, Option<f64>) {
    let (Some(latitude), Some(longitude)) = saved else {
        return saved;
    };
    let exchanged = latitude.abs() > 90.0 && latitude.abs() <= 180.0 && longitude.abs() <= 90.0;
    if exchanged {
        (saved.1, saved.0)
    } else {
        saved
    }
}

/// Marks the ID of a place that a user added.
const USER_PLACE: &str = "UgcPoiEx_";

/// Where a post was made. `id` is the ID of the place it names. WeChat's places have the coordinates its pins have.
/// A place a user added and a post that names only a city have the device's
/// own position, which is WGS-84 already.
fn moment_location(place: &wechat_profile::MomentLocation, id: Option<&str>) -> MomentLocation {
    let raw = |degrees: f32| (degrees != 0.0).then_some(f64::from(degrees));
    let saved = in_order((raw(place.latitude), raw(place.longitude)));
    let from_device = id.map_or(place.poi_name.is_empty(), |id| id.contains(USER_PLACE));
    let (latitude, longitude) = match (saved.0.zip(saved.1), from_device) {
        (Some(point), false) => {
            let point = crate::coordinates::wechat_to_wgs84(point);
            (Some(point.0), Some(point.1))
        }
        _ => saved,
    };
    MomentLocation {
        name: non_empty(&place.poi_name),
        address: non_empty(&place.poi_address),
        city: non_empty(&place.city),
        latitude,
        longitude,
        wechat_latitude: saved.0,
        wechat_longitude: saved.1,
    }
}

/// Build the API payload of a stored post and its share card, if it has one.
/// `own` is this account's WeChat ID.
/// `files` says which files of its media are offered (all when `None`), and
/// `place_id` which place it names.
pub(crate) fn moment(
    post: &MomentPost,
    card: Option<&MomentCard>,
    channels: Option<&MomentChannelsPost>,
    files: Option<&MomentMediaFiles>,
    place_id: Option<&str>,
    own: Option<&str>,
) -> Moment {
    let full = files != Some(&MomentMediaFiles::ThumbnailOnly);
    let share = share(post, card);
    let kind = kind(post, share.as_ref());
    let extra = &post.extra;
    let mut media: Vec<MomentMediaItem> = post
        .media
        .iter()
        .enumerate()
        .map(|(index, m)| MomentMediaItem {
            index: index as u32,
            kind: if m.is_video() {
                MomentMediaKind::Video
            } else {
                MomentMediaKind::Image
            },
            width: positive(m.width),
            height: positive(m.height),
            duration_seconds: (m.video_duration > 0.0).then_some(f64::from(m.video_duration)),
            full,
        })
        .collect();
    if media.is_empty() && kind == MomentKind::Channels {
        if let Some(channels) = channels {
            let has_cover = !channels.cover_url.is_empty()
                && wechat_protocol::media::validate_link_thumbnail_url(&channels.cover_url).is_ok();
            let playable = channels.video.is_some();
            if has_cover || playable {
                media.push(MomentMediaItem {
                    index: 0,
                    kind: if playable {
                        MomentMediaKind::Video
                    } else {
                        MomentMediaKind::Image
                    },
                    width: positive(channels.width),
                    height: positive(channels.height),
                    duration_seconds: (channels.duration_seconds > 0)
                        .then_some(f64::from(channels.duration_seconds)),
                    full: playable,
                });
            }
        }
    }
    let likes = extra
        .likes
        .iter()
        .map(|l| MomentLike {
            user: l.username.clone(),
            name: non_empty(&l.nickname),
            at: i64::from(l.create_time),
        })
        .collect();
    let comments = extra
        .comments
        .iter()
        .filter(|c| !c.deleted)
        .map(|c| {
            let id = |id64: u64, id32: i32| {
                if id64 != 0 {
                    id64.to_string()
                } else {
                    id32.to_string()
                }
            };
            let replies = c.ref_comment_64id != 0 || c.ref_comment_id != 0;
            MomentComment {
                id: id(c.comment_64id, c.comment_id),
                user: c.username.clone(),
                name: non_empty(&c.nickname),
                text: c.content.clone(),
                reply_to: replies.then(|| MomentReplyTo {
                    id: id(c.ref_comment_64id, c.ref_comment_id),
                    user: c.ref_username.clone(),
                }),
                at: i64::from(c.create_time),
                image_count: c.image_count.max(c.images.len() as u32),
                stickers: c
                    .emojis
                    .iter()
                    .map(|e| MomentSticker {
                        md5: e.md5.clone(),
                        width: u32::try_from(e.width).ok().filter(|w| *w > 0),
                        height: u32::try_from(e.height).ok().filter(|h| *h > 0),
                    })
                    .collect(),
            }
        })
        .collect();
    let location = post
        .location
        .as_ref()
        .map(|place| moment_location(place, place_id));
    Moment {
        id: post.id.to_string(),
        author: post.username.clone(),
        author_name: non_empty(&extra.nickname),
        created_at: i64::from(post.create_time),
        text: post.content_desc.clone(),
        kind,
        media,
        share,
        location,
        liked_by_me: own.is_some_and(|own| extra.likes.iter().any(|l| l.username == own)),
        // Set by the readers that return a whole post, from the stored row.
        pinned: false,
        deleted: false,
        likes,
        comments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_converted_unless_its_position_is_the_devices_own() {
        // A reference pair of `coordinates_tests`, in the 32-bit numbers a post has.
        let place = |id: &str, poi_name: &str, latitude: f32, longitude: f32| {
            let place = wechat_profile::MomentLocation {
                city: "City".into(),
                poi_name: poi_name.into(),
                latitude,
                longitude,
                ..Default::default()
            };
            moment_location(&place, Some(id).filter(|id| !id.is_empty()))
        };
        let close = |value: Option<f64>, expected: f64| (value.unwrap() - expected).abs() < 1e-5;
        for (id, name) in [("qqmap_1", "Place"), ("", "Place")] {
            let shifted = place(id, name, 39.913_345, 116.384_05);
            assert!(close(shifted.latitude, 39.911_954), "{shifted:?}");
            assert!(close(shifted.longitude, 116.377_817), "{shifted:?}");
            assert!(close(shifted.wechat_latitude, 39.913_345));
            assert!(close(shifted.wechat_longitude, 116.384_05));
        }
        for (id, name) in [("UgcPoiEx_1", "Place"), ("", "")] {
            let own = place(id, name, 39.913_345, 116.384_05);
            assert_eq!(own.latitude, own.wechat_latitude);
            assert_eq!(own.longitude, own.wechat_longitude);
        }
        let abroad = place("foursquare_1", "Place", 37.5, -122.25);
        assert_eq!(
            (abroad.latitude, abroad.longitude),
            (Some(37.5), Some(-122.25))
        );
        assert_eq!(place("qqmap_1", "Place", 0.0, 0.0).latitude, None);
    }

    #[test]
    fn an_exchanged_position_is_put_in_order_only_when_its_latitude_is_impossible() {
        let read = |id: &str, latitude: f32, longitude: f32| {
            let place = wechat_profile::MomentLocation {
                poi_name: "Place".into(),
                latitude,
                longitude,
                ..Default::default()
            };
            let place = moment_location(&place, Some(id));
            [
                place.latitude,
                place.longitude,
                place.wechat_latitude,
                place.wechat_longitude,
            ]
        };
        // In order before the conversion, so both ways round read the same.
        for id in ["qqmap_1", "UgcPoiEx_1"] {
            let position = read(id, 39.913_345, 116.384_05);
            assert_eq!(read(id, 116.384_05, 39.913_345), position, "{id}");
        }
        let west = [Some(37.5), Some(-122.25), Some(37.5), Some(-122.25)];
        assert_eq!(read("foursquare_1", -122.25, 37.5), west);
        // Possible as saved, or not a position either way round.
        for (latitude, longitude) in [(2.25, 48.75), (90.0, 45.0), (116.5, 91.5), (200.5, 39.5)] {
            let saved = [latitude, longitude, latitude, longitude].map(|n| Some(f64::from(n)));
            assert_eq!(read("foursquare_1", latitude, longitude), saved);
        }
    }

    #[test]
    fn article_addresses_keep_only_public_parameters() {
        assert_eq!(
            public_article("http://mp.weixin.qq.com/s?__biz=a&pass_ticket=private&sn=b#rd")
                .as_deref(),
            Some("https://mp.weixin.qq.com/s?__biz=a&sn=b")
        );
        for value in [
            "https://mp.weixin.qq.com.invalid/s",
            "https://user@mp.weixin.qq.com/s",
            "https://mp.weixin.qq.com:444/s",
            "https://mp.weixin.qq.com/other",
        ] {
            assert!(public_article(value).is_none(), "{value}");
        }
    }

    fn post(content_type: u32, xml_extra: &str) -> MomentPost {
        let xml = format!(
            "<SnsDataItem><TimelineObject><id>18446744073709551615</id><username>wxid_a</username>\
             <createTime>5</createTime><contentDesc>hello</contentDesc><ContentObject>\
             <type>{content_type}</type>{xml_extra}</ContentObject></TimelineObject><LocalExtraInfo>\
             <nickname>A</nickname><like_user_list><user_comment><username>wxid_self</username>\
             <type>1</type><create_time>6</create_time></user_comment></like_user_list>\
             <comment_user_list><user_comment><comment_id>9</comment_id><username>wxid_b</username>\
             <content>hi</content><type>2</type><ref_comment_id>3</ref_comment_id>\
             <ref_username>wxid_c</ref_username></user_comment><user_comment><comment_id>10</comment_id>\
             <b_deleted>1</b_deleted></user_comment></comment_user_list><like_flag>1</like_flag>\
             </LocalExtraInfo></SnsDataItem>"
        );
        MomentPost::parse(&xml).unwrap()
    }

    #[test]
    fn posts_become_payloads_with_likes_from_the_like_list() {
        let m = moment(
            &post(1, "<mediaList><media><id>1</id><type>2</type><size width=\"10\" height=\"20\"/></media></mediaList>"),
            None,
            None,
            None,
            None,
            Some("wxid_self"),
        );
        assert_eq!(m.id, "18446744073709551615");
        assert_eq!((m.kind, m.text.as_str()), (MomentKind::Images, "hello"));
        assert_eq!((m.media[0].width, m.media[0].height), (Some(10), Some(20)));
        assert!(m.liked_by_me);
        assert_eq!(m.comments.len(), 1);
        let reply = m.comments[0].reply_to.as_ref().unwrap();
        assert_eq!((reply.id.as_str(), reply.user.as_str()), ("3", "wxid_c"));
        assert!(!moment(&post(2, ""), None, None, None, None, Some("wxid_other")).liked_by_me);
        assert_eq!(
            moment(&post(2, ""), None, None, None, None, None).kind,
            MomentKind::Text
        );
        let channels = moment(
            &post(
                28,
                "<finderFeed><nickname>N</nickname><desc>D</desc></finderFeed>",
            ),
            None,
            None,
            None,
            None,
            None,
        );
        assert_eq!(channels.kind, MomentKind::Channels);
        assert_eq!(channels.share.unwrap().source.as_deref(), Some("N"));
        let link = moment(
            &post(
                3,
                "<title>T</title><contentUrl>https://example.invalid/p</contentUrl>",
            ),
            None,
            None,
            None,
            None,
            None,
        );
        assert_eq!(link.kind, MomentKind::Link);
        assert_eq!(
            link.share.unwrap().url.as_deref(),
            Some("https://example.invalid/p")
        );
    }

    /// The payload of a server post written by the store first, so the post
    /// and its card are read from the stored form.
    fn staged(content: &str, timeline: &str) -> Moment {
        let xml = format!(
            "<TimelineObject><id>1</id><username>wxid_a</username><createTime>5</createTime>\
             <ContentObject>{content}</ContentObject>{timeline}</TimelineObject>"
        );
        let object = wechat_profile::MomentObject {
            id: 7,
            create_time: 5,
            object_desc: xml.into_bytes(),
            ..Default::default()
        };
        let row = wechat_profile::stage_moment(&object, true)
            .unwrap()
            .content
            .unwrap();
        let card = MomentCard::parse(&row).unwrap();
        let channels = MomentChannelsPost::parse(&row).unwrap();
        moment(
            &MomentPost::parse(&row).unwrap(),
            card.as_ref(),
            channels.as_ref(),
            None,
            None,
            None,
        )
    }

    #[test]
    fn cards_become_shares_with_only_web_addresses() {
        let m = staged(
            "<contentStyle>4</contentStyle><title>Song</title>\
             <contentUrl>javascript:alert(1)</contentUrl>",
            "<appInfo><appName>Player</appName></appInfo><musicInfo><singer>Singer</singer>\
             <dataUrl>https://music.invalid/a.mp3</dataUrl><lowBandUrl>ftp://music.invalid/l</lowBandUrl>\
             <nsCoverImg>https://music.invalid/c.jpg</nsCoverImg></musicInfo>",
        );
        assert_eq!(m.kind, MomentKind::Music);
        let share = m.share.unwrap();
        assert_eq!(share.kind, MomentShareKind::Music);
        assert_eq!(share.title, "Song");
        assert_eq!(share.subtitle.as_deref(), Some("Singer"));
        assert_eq!(share.source.as_deref(), Some("Player"));
        assert!(share.url.is_none() && share.low_audio_url.is_none());
        assert_eq!(
            share.audio_url.as_deref(),
            Some("https://music.invalid/a.mp3")
        );
        assert_eq!(
            share.cover_url.as_deref(),
            Some("https://music.invalid/c.jpg")
        );

        let live = staged(
            "<contentStyle>34</contentStyle><finderLiveInvite><finderLiveID>42</finderLiveID>\
             <nickname>Host</nickname><desc>Live</desc></finderLiveInvite>",
            "",
        );
        assert_eq!(live.kind, MomentKind::ChannelsLive);
        let share = live.share.unwrap();
        assert_eq!(
            (share.title.as_str(), share.item_id.as_deref()),
            ("Live", Some("42"))
        );
        assert!(share.url.is_none());

        let mini = staged(
            "<contentStyle>30</contentStyle><title>Shop</title>",
            "<weappInfo><appUserName>gh_sample@app</appUserName></weappInfo>",
        );
        assert_eq!(mini.kind, MomentKind::MiniProgram);
        assert_eq!(mini.share.unwrap().app_id.as_deref(), Some("gh_sample@app"));
    }

    #[test]
    fn channels_posts_come_from_the_type_alone() {
        let feed = "<finderFeed><nickname>N</nickname><desc>D</desc></finderFeed>";
        let m = staged(&format!("<contentStyle>28</contentStyle>{feed}"), "");
        assert_eq!(m.kind, MomentKind::Channels);
        let share = m.share.unwrap();
        assert_eq!(
            (share.kind, share.title.as_str(), share.source.as_deref()),
            (MomentShareKind::Channels, "D", Some("N"))
        );
        assert!(share.url.is_none());
        // A Channels post without the element is still one.
        let m = staged("<contentStyle>28</contentStyle><title>T</title>", "");
        assert_eq!(
            (m.kind, m.share.unwrap().title.as_str()),
            (MomentKind::Channels, "T")
        );
        // Other types stay what their type says, whatever elements they hold.
        for (content_type, kind) in [
            (1, MomentKind::Images),
            (2, MomentKind::Text),
            (3, MomentKind::Link),
            (15, MomentKind::Video),
        ] {
            let m = staged(
                &format!(
                    "<contentStyle>{content_type}</contentStyle><title>T</title>\
                     <contentUrl>https://example.invalid/p</contentUrl>{feed}"
                ),
                "",
            );
            assert_eq!(m.kind, kind, "{content_type}");
        }
    }

    #[test]
    fn channels_and_live_sources_prefer_the_finder_feed_author() {
        let live =
            "<finderLive><finderLiveID>42</finderLiveID><nickname>Host</nickname></finderLive>";
        let feed = "<finderFeed><nickname>Author</nickname></finderFeed>";
        let source = |content: &str| staged(content, "").share.unwrap().source;
        // Types 28 and 34 name `<finderFeed>`'s author when there is one,
        // else the live stream's.
        assert_eq!(
            source(&format!("<contentStyle>28</contentStyle>{live}")).as_deref(),
            Some("Host")
        );
        assert_eq!(
            source(&format!("<contentStyle>28</contentStyle>{live}{feed}")).as_deref(),
            Some("Author")
        );
        assert_eq!(
            source(&format!("<contentStyle>34</contentStyle>{live}{feed}")).as_deref(),
            Some("Author")
        );
        assert_eq!(
            source(&format!("<contentStyle>34</contentStyle>{live}")).as_deref(),
            Some("Host")
        );
    }

    #[test]
    fn channels_media_and_live_status_map_into_moment_payloads() {
        let playable = staged(
            concat!(
                "<contentStyle>28</contentStyle><finderFeed>",
                "<objectId>18446744073709551000</objectId>",
                "<objectNonceId>12345678901234567890_0_38_12_4</objectNonceId>",
                "<feedType>4</feedType><nickname>Studio</nickname><desc>Harbor dusk</desc>",
                "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
                "<coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
                "<width>1080</width><height>1920</height><videoPlayDuration>96</videoPlayDuration>",
                "</media></mediaList></finderFeed>",
            ),
            "",
        );
        assert_eq!(playable.kind, MomentKind::Channels);
        assert_eq!(playable.media.len(), 1);
        assert_eq!(playable.media[0].index, 0);
        assert_eq!(playable.media[0].kind, MomentMediaKind::Video);
        assert_eq!(playable.media[0].width, Some(1080));
        assert_eq!(playable.media[0].height, Some(1920));
        assert_eq!(playable.media[0].duration_seconds, Some(96.0));
        assert!(playable.media[0].full);

        let cover_only = staged(
            concat!(
                "<contentStyle>28</contentStyle><finderFeed>",
                "<feedType>2</feedType><nickname>Studio</nickname><desc>Photo set</desc>",
                "<mediaCount>2</mediaCount><mediaList><media><mediaType>2</mediaType>",
                "<coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
                "<width>720</width><height>960</height></media></mediaList></finderFeed>",
            ),
            "",
        );
        assert_eq!(cover_only.media.len(), 1);
        assert_eq!(cover_only.media[0].kind, MomentMediaKind::Image);
        assert!(!cover_only.media[0].full);

        let invalid_cover = staged(
            concat!(
                "<contentStyle>28</contentStyle><finderFeed><nickname>Studio</nickname>",
                "<desc>Private cover</desc><mediaList><media>",
                "<coverUrl>http://127.0.0.1/private.jpg</coverUrl></media></mediaList></finderFeed>",
            ),
            "",
        );
        assert!(invalid_cover.media.is_empty());

        for (raw, expected) in [
            ("<liveStatus>1</liveStatus>", Some(ChannelsLiveStatus::Live)),
            (
                "<liveStatus>2</liveStatus>",
                Some(ChannelsLiveStatus::Ended),
            ),
            (
                "<liveStatus>9</liveStatus>",
                Some(ChannelsLiveStatus::Unknown),
            ),
            ("", None),
        ] {
            let live = staged(
                &format!(
                    "<contentStyle>34</contentStyle><finderLive><finderLiveID>42</finderLiveID>\
                     <nickname>Host</nickname><desc>Live</desc>{raw}</finderLive>"
                ),
                "",
            );
            assert_eq!(live.share.unwrap().live_status, expected, "{raw}");
        }
    }
}
