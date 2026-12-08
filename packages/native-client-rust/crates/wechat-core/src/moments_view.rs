//! Turning stored Moments posts into API payloads, and server post objects
//! into the profile's input.
use crate::moments_types::*;
use wechat_profile::{
    MomentObject, MomentObjectComment, MomentObjectEmoji, MomentPost, MomentRichShareKind,
    MOMENT_CONTENT_LINK, MOMENT_CONTENT_PHOTOS, MOMENT_CONTENT_TEXT, MOMENT_CONTENT_VIDEO,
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

fn share(post: &MomentPost) -> Option<MomentShare> {
    if let Some(feed) = &post.finder_feed {
        return Some(MomentShare {
            kind: MomentShareKind::Channels,
            title: Some(feed.desc.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| post.title.clone()),
            source: non_empty(&feed.nickname),
            url: None,
            ..Default::default()
        });
    }
    if let Some(url) = public_article(&post.content_url) {
        return Some(MomentShare {
            kind: MomentShareKind::Article,
            title: post.title.clone(),
            source: non_empty(&post.source_nickname),
            url: Some(url),
            ..Default::default()
        });
    }
    if let Some(rich) = &post.rich_share {
        let kind = match rich.kind {
            Some(MomentRichShareKind::Music) => MomentShareKind::Music,
            Some(MomentRichShareKind::TingListen) => MomentShareKind::TingListen,
            Some(MomentRichShareKind::TingCategory) => MomentShareKind::TingCategory,
            Some(MomentRichShareKind::ChannelsLive) => MomentShareKind::ChannelsLive,
            Some(MomentRichShareKind::ChannelsMegaVideo) => MomentShareKind::ChannelsMegaVideo,
            Some(MomentRichShareKind::ChannelsOther) => MomentShareKind::Channels,
            Some(MomentRichShareKind::MiniProgram) => MomentShareKind::MiniProgram,
            Some(MomentRichShareKind::LiteApp) => MomentShareKind::LiteApp,
            Some(MomentRichShareKind::Note) => MomentShareKind::Note,
            Some(MomentRichShareKind::VideoLink) | None => MomentShareKind::Link,
        };
        return Some(MomentShare {
            kind,
            title: if rich.title.is_empty() {
                post.title.clone()
            } else {
                rich.title.clone()
            },
            source: non_empty(&rich.source).or_else(|| non_empty(&post.source_nickname)),
            url: rich
                .web_url
                .clone()
                .or_else(|| web_address(&post.content_url)),
            subtitle: rich.subtitle.clone(),
            album: rich.album.clone(),
            audio_url: rich.audio_url.clone(),
            low_audio_url: rich.low_audio_url.clone(),
            cover_url: rich.cover_url.clone(),
            app_id: rich.app_id.clone(),
            duration_ms: rich.duration_ms,
            item_id: rich.item_id.clone(),
        });
    }
    (post.content_type == MOMENT_CONTENT_LINK).then(|| MomentShare {
        kind: MomentShareKind::Link,
        title: post.title.clone(),
        source: non_empty(&post.source_nickname),
        url: web_address(&post.content_url),
        ..Default::default()
    })
}

fn kind(post: &MomentPost, share: Option<&MomentShare>) -> MomentKind {
    match (share.map(|s| s.kind), post.content_type) {
        (Some(MomentShareKind::Channels), _) => MomentKind::Channels,
        (Some(MomentShareKind::Article), _) => MomentKind::Article,
        (Some(MomentShareKind::Link), _) => MomentKind::Link,
        (Some(MomentShareKind::Music), _) => MomentKind::Music,
        (Some(MomentShareKind::TingListen), _) => MomentKind::TingListen,
        (Some(MomentShareKind::TingCategory), _) => MomentKind::TingCategory,
        (Some(MomentShareKind::ChannelsLive), _) => MomentKind::ChannelsLive,
        (Some(MomentShareKind::ChannelsMegaVideo), _) => MomentKind::ChannelsMegaVideo,
        (Some(MomentShareKind::MiniProgram), _) => MomentKind::MiniProgram,
        (Some(MomentShareKind::LiteApp), _) => MomentKind::LiteApp,
        (Some(MomentShareKind::Note), _) => MomentKind::Note,
        (None, MOMENT_CONTENT_PHOTOS) => MomentKind::Images,
        (None, MOMENT_CONTENT_VIDEO) => MomentKind::Video,
        (None, MOMENT_CONTENT_TEXT) => MomentKind::Text,
        _ => MomentKind::Other,
    }
}

fn positive(value: u32) -> Option<u32> {
    (value > 0).then_some(value)
}

/// Build the API payload of a stored post. `own` is this account's WeChat ID.
pub(crate) fn moment(post: &MomentPost, own: Option<&str>) -> Moment {
    let share = share(post);
    let kind = kind(post, share.as_ref());
    let extra = &post.extra;
    let media = post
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
        })
        .collect();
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
    let location = post.location.as_ref().map(|l| MomentLocation {
        name: non_empty(&l.poi_name),
        address: non_empty(&l.poi_address),
        city: non_empty(&l.city),
        latitude: (l.latitude != 0.0).then_some(f64::from(l.latitude)),
        longitude: (l.longitude != 0.0).then_some(f64::from(l.longitude)),
    });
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
        likes,
        comments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            Some("wxid_self"),
        );
        assert_eq!(m.id, "18446744073709551615");
        assert_eq!((m.kind, m.text.as_str()), (MomentKind::Images, "hello"));
        assert_eq!((m.media[0].width, m.media[0].height), (Some(10), Some(20)));
        assert!(m.liked_by_me);
        assert_eq!(m.comments.len(), 1);
        let reply = m.comments[0].reply_to.as_ref().unwrap();
        assert_eq!((reply.id.as_str(), reply.user.as_str()), ("3", "wxid_c"));
        assert!(!moment(&post(2, ""), Some("wxid_other")).liked_by_me);
        assert_eq!(moment(&post(2, ""), None).kind, MomentKind::Text);
        let channels = moment(
            &post(
                28,
                "<finderFeed><nickname>N</nickname><desc>D</desc></finderFeed>",
            ),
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
        );
        assert_eq!(link.kind, MomentKind::Link);
        assert_eq!(
            link.share.unwrap().url.as_deref(),
            Some("https://example.invalid/p")
        );
    }

    #[test]
    fn parses_rich_share_cards_for_all_supported_content_styles() {
        let music = moment(
            &MomentPost::parse(
                "<TimelineObject><id>1</id><username>u</username>\
                 <musicInfo><title>Song</title><singer>Singer</singer>\
                 <dataUrl>https://example.invalid/song.mp3</dataUrl>\
                 <webUrl>https://example.invalid/song</webUrl></musicInfo>\
                 <ContentObject><contentStyle>4</contentStyle>\
                 <musicShareItem><mid>m1</mid><musicDuration>180000</musicDuration>\
                 <mvAlbumName>Album</mvAlbumName></musicShareItem>\
                 </ContentObject></TimelineObject>",
            )
            .unwrap(),
            None,
        );
        assert_eq!(music.kind, MomentKind::Music);
        let s = music.share.unwrap();
        assert_eq!(s.kind, MomentShareKind::Music);
        assert_eq!(s.title, "Song");
        assert_eq!(s.subtitle.as_deref(), Some("Singer"));
        assert_eq!(s.album.as_deref(), Some("Album"));
        assert_eq!(
            s.audio_url.as_deref(),
            Some("https://example.invalid/song.mp3")
        );
        assert_eq!(s.duration_ms, Some(180_000));
        assert_eq!(s.item_id.as_deref(), Some("m1"));

        let ting = moment(
            &post(
                47,
                "<title>Listen</title><tingListenItem><listenId>tl_1</listenId></tingListenItem>",
            ),
            None,
        );
        assert_eq!(ting.kind, MomentKind::TingListen);
        assert_eq!(ting.share.unwrap().item_id.as_deref(), Some("tl_1"));

        let ting_cat = moment(
            &post(48, "<title>Playlist</title><tingCategoryItem><categoryId>tc_1</categoryId></tingCategoryItem>"),
            None,
        );
        assert_eq!(ting_cat.kind, MomentKind::TingCategory);
        assert_eq!(ting_cat.share.unwrap().item_id.as_deref(), Some("tc_1"));

        let live = moment(
            &post(34, "<finderLiveInvite><liveId>l1</liveId><nickname>Host</nickname><desc>Live</desc></finderLiveInvite>"),
            None,
        );
        assert_eq!(live.kind, MomentKind::ChannelsLive);
        assert_eq!(live.share.unwrap().item_id.as_deref(), Some("l1"));

        let mega = moment(
            &post(36, "<finderMegaVideo><objectId>mv1</objectId><nickname>Maker</nickname><desc>Long</desc></finderMegaVideo>"),
            None,
        );
        assert_eq!(mega.kind, MomentKind::ChannelsMegaVideo);
        assert_eq!(mega.share.unwrap().item_id.as_deref(), Some("mv1"));

        let mini = moment(
            &MomentPost::parse(
                "<TimelineObject><id>2</id><username>u</username>\
                 <weappInfo><appUserName>gh_app@app</appUserName><pagePath>pages/index</pagePath></weappInfo>\
                 <ContentObject><contentStyle>30</contentStyle><title>Mini</title></ContentObject></TimelineObject>",
            )
            .unwrap(),
            None,
        );
        assert_eq!(mini.kind, MomentKind::MiniProgram);
        assert_eq!(mini.share.unwrap().app_id.as_deref(), Some("gh_app@app"));

        let lite = moment(
            &MomentPost::parse(
                "<TimelineObject><id>3</id><username>u</username>\
                 <liteApp><appId>wxalite123</appId><path>pages/main</path></liteApp>\
                 <ContentObject><contentStyle>41</contentStyle><title>Lite</title></ContentObject></TimelineObject>",
            )
            .unwrap(),
            None,
        );
        assert_eq!(lite.kind, MomentKind::LiteApp);
        assert_eq!(lite.share.unwrap().app_id.as_deref(), Some("wxalite123"));

        let note = moment(
            &post(
                26,
                "<title>Note</title><noteinfo><noteauthor>Author</noteauthor></noteinfo>",
            ),
            None,
        );
        assert_eq!(note.kind, MomentKind::Note);
        assert_eq!(note.share.unwrap().source.as_deref(), Some("Author"));

        let unsafe_music = moment(
            &post(
                4,
                "<title>Bad</title><contentUrl>javascript:alert(1)</contentUrl>",
            ),
            None,
        );
        assert_eq!(unsafe_music.kind, MomentKind::Music);
        assert!(unsafe_music.share.unwrap().url.is_none());
    }
}
