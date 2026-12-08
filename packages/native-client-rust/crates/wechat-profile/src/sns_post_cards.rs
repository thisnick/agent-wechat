//! Rich card parsing for stored Moments `<TimelineObject>` payloads.
use super::post::{MOMENT_CONTENT_PHOTOS, MOMENT_CONTENT_TEXT, MOMENT_CONTENT_VIDEO};
use super::sns_xml::{as_u32, Src};

const CONTENT_MUSIC: u32 = 4;
const CONTENT_VIDEO_LINK: u32 = 5;
const CONTENT_NOTE: u32 = 26;
const CONTENT_MINI_PROGRAM: u32 = 30;
const CONTENT_CHANNELS_ACCOUNT: u32 = 32;
const CONTENT_CHANNELS_TOPIC: u32 = 33;
const CONTENT_CHANNELS_LIVE: u32 = 34;
const CONTENT_CHANNELS_SHOP: u32 = 35;
const CONTENT_CHANNELS_MEGA_VIDEO: u32 = 36;
const CONTENT_LITE_APP: u32 = 41;
const CONTENT_MUSIC_SHARE: u32 = 42;
const CONTENT_TING_LISTEN: u32 = 47;
const CONTENT_TING_CATEGORY: u32 = 48;

/// Kind of rich share card carried by a stored Moments post.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MomentRichShareKind {
    /// Song or music-video card (`contentStyle` 4 or 42).
    Music,
    /// Ting single listen item (`contentStyle` 47).
    TingListen,
    /// Ting category / playlist (`contentStyle` 48).
    TingCategory,
    /// Channels live stream or invite (`contentStyle` 34).
    ChannelsLive,
    /// Channels mega video (`contentStyle` 36).
    ChannelsMegaVideo,
    /// Channels topic, shop, or account card (`contentStyle` 32, 33, 35).
    ChannelsOther,
    /// Mini Program card (`contentStyle` 30).
    MiniProgram,
    /// LiteApp card (`contentStyle` 41).
    LiteApp,
    /// WeChat Note card (`contentStyle` 26).
    Note,
    /// Shared video link (`contentStyle` 5).
    VideoLink,
}

/// Structured metadata extracted from rich Moments cards (`<musicInfo>`,
/// `<musicShareItem>`, `<tingListenItem>`, `<finderLiveInvite>`, `<weappInfo>`, etc.).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MomentRichShare {
    /// Rich card kind.
    pub kind: Option<MomentRichShareKind>,
    /// Card title.
    pub title: String,
    /// Source display name, publisher, or app name.
    pub source: String,
    /// Optional subtitle, singer, or path.
    pub subtitle: Option<String>,
    /// Optional album name.
    pub album: Option<String>,
    /// Optional validated http/https web URL.
    pub web_url: Option<String>,
    /// Optional validated http/https audio or stream URL.
    pub audio_url: Option<String>,
    /// Optional validated http/https low-bandwidth audio URL.
    pub low_audio_url: Option<String>,
    /// Optional validated http/https cover URL.
    pub cover_url: Option<String>,
    /// Optional source app ID.
    pub app_id: Option<String>,
    /// Optional duration in milliseconds.
    pub duration_ms: Option<u32>,
    /// Optional item identifier (song `mid`, Ting `listenId`/`categoryId`, Channels `liveId`/`objectId`).
    pub item_id: Option<String>,
}

struct ShareContext {
    app_name: Option<String>,
    app_id: Option<String>,
    base_web_url: Option<String>,
    base_cover: Option<String>,
}

impl ShareContext {
    fn make(
        &self,
        kind: MomentRichShareKind,
        title: Option<String>,
        source: Option<String>,
    ) -> MomentRichShare {
        MomentRichShare {
            kind: Some(kind),
            title: title.unwrap_or_default(),
            source: source.or_else(|| self.app_name.clone()).unwrap_or_default(),
            cover_url: self.base_cover.clone(),
            app_id: self.app_id.clone(),
            web_url: self.base_web_url.clone(),
            ..Default::default()
        }
    }
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn web_url(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 8192
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (!host.is_empty()).then(|| trimmed.to_owned())
}

fn first_str(nodes: &[Src<'_, '_>], tags: &[&str]) -> Option<String> {
    for &node in nodes {
        if !node.present() {
            continue;
        }
        for &tag in tags {
            if let Some(v) = non_empty(node.str(tag)) {
                return Some(v);
            }
        }
    }
    None
}

fn first_url(nodes: &[Src<'_, '_>], tags: &[&str]) -> Option<String> {
    for &node in nodes {
        if !node.present() {
            continue;
        }
        for &tag in tags {
            if let Some(u) = web_url(node.str(tag)) {
                return Some(u);
            }
        }
    }
    None
}

fn parse_channels_or_ting(
    c: Src<'_, '_>,
    first_media: Src<'_, '_>,
    content_type: u32,
    ctx: &ShareContext,
) -> Option<MomentRichShare> {
    let live = if c.child("finderLiveInvite").present() {
        c.child("finderLiveInvite")
    } else {
        c.child("finderLive")
    };
    if content_type == CONTENT_CHANNELS_LIVE || live.present() {
        let mut s = ctx.make(
            MomentRichShareKind::ChannelsLive,
            first_str(&[live, c], &["desc", "title"]),
            first_str(&[live], &["nickname"]),
        );
        s.cover_url =
            first_url(&[live, first_media], &["coverUrl", "headUrl", "thumbUrl"]).or(s.cover_url);
        s.item_id = first_str(&[live], &["liveId", "objectId"]);
        return Some(s);
    }
    let mega = c.child("finderMegaVideo");
    if content_type == CONTENT_CHANNELS_MEGA_VIDEO || mega.present() {
        let mut s = ctx.make(
            MomentRichShareKind::ChannelsMegaVideo,
            first_str(&[mega, c], &["desc", "title"]),
            first_str(&[mega], &["nickname"]),
        );
        s.cover_url = first_url(
            &[mega.child("mediaList").child("media"), mega],
            &["coverUrl", "thumbUrl", "avatar"],
        )
        .or(s.cover_url);
        s.item_id = first_str(&[mega], &["objectId"]);
        return Some(s);
    }
    let ting_listen = c.child("tingListenItem");
    if content_type == CONTENT_TING_LISTEN || ting_listen.present() {
        let ting_music = ting_listen.child("music_info");
        let mut s = ctx.make(
            MomentRichShareKind::TingListen,
            first_str(&[c, first_media, ting_music], &["title", "song_name"]),
            None,
        );
        s.subtitle = first_str(&[c, first_media, ting_music], &["description", "singer"]);
        s.web_url = first_url(&[ting_music], &["music_weburl", "webUrl"]).or(s.web_url);
        s.audio_url = first_url(
            &[ting_music, first_media, c],
            &["music_data_url", "dataUrl", "dataurl"],
        );
        s.cover_url = first_url(
            &[ting_music, c, first_media],
            &["album_url", "songalbumurl", "coverUrl", "thumbUrl"],
        )
        .or(s.cover_url);
        s.item_id = first_str(&[ting_listen], &["listenId"]);
        return Some(s);
    }
    let ting_cat = c.child("tingCategoryItem");
    if content_type == CONTENT_TING_CATEGORY || ting_cat.present() {
        let mut s = ctx.make(
            MomentRichShareKind::TingCategory,
            first_str(&[c], &["title"]),
            None,
        );
        s.subtitle = first_str(&[c], &["description"]);
        s.item_id = first_str(&[ting_cat], &["categoryId"]);
        return Some(s);
    }
    None
}

fn parse_music(
    t: Src<'_, '_>,
    c: Src<'_, '_>,
    first_media: Src<'_, '_>,
    content_type: u32,
    ctx: &ShareContext,
) -> Option<MomentRichShare> {
    let music_info = if t.child("musicInfo").present() {
        t.child("musicInfo")
    } else if t.child("music_info").present() {
        t.child("music_info")
    } else {
        c.child("music_info")
    };
    let music_share = c.child("musicShareItem");
    if !matches!(content_type, CONTENT_MUSIC | CONTENT_MUSIC_SHARE)
        && !music_info.present()
        && !music_share.present()
    {
        return None;
    }
    let title = first_str(
        &[music_info, c, first_media],
        &["title", "song_title", "song_name"],
    );
    let singer = first_str(
        &[music_share, music_info, c, first_media],
        &["mvSingerName", "singer", "description"],
    );
    let mut s = ctx.make(
        MomentRichShareKind::Music,
        title,
        ctx.app_name.clone().or_else(|| singer.clone()),
    );
    s.subtitle = singer;
    s.album = first_str(&[music_share], &["mvAlbumName"]);
    s.web_url = first_url(&[music_info], &["webUrl", "music_weburl"]).or(s.web_url);
    s.audio_url = first_url(
        &[music_info, first_media, c],
        &[
            "dataUrl",
            "dataurl",
            "music_data_url",
            "streamdataurl",
            "url",
        ],
    );
    s.low_audio_url = first_url(
        &[music_info, c, first_media],
        &["lowBandUrl", "lowBandDataUrl", "lowdataurl"],
    );
    s.cover_url = first_url(
        &[music_share, music_info, c, first_media],
        &[
            "mvCoverUrl",
            "songalbumurl",
            "album_url",
            "singer_pic",
            "coverUrl",
            "thumbUrl",
        ],
    )
    .or(s.cover_url);
    s.app_id = ctx
        .app_id
        .clone()
        .or_else(|| first_str(&[music_share], &["appIdForSourceDisplay"]))
        .or_else(|| first_str(&[music_info], &["appId", "music_appid"]));
    s.duration_ms = first_str(&[music_share, music_info], &["musicDuration", "duration"])
        .map(|v| as_u32(&v))
        .filter(|v| *v > 0);
    s.item_id = first_str(&[music_share, music_info], &["mid", "music_getlink_mid"]);
    Some(s)
}

/// Extract structured rich-card metadata from a parsed `<TimelineObject>` (`t`)
/// and its `<ContentObject>` (`c`). Returns `None` for plain text, photo, or video posts.
pub(crate) fn parse_rich_share(
    t: Src<'_, '_>,
    c: Src<'_, '_>,
    content_type: u32,
) -> Option<MomentRichShare> {
    if matches!(
        content_type,
        MOMENT_CONTENT_PHOTOS | MOMENT_CONTENT_TEXT | MOMENT_CONTENT_VIDEO
    ) {
        return None;
    }
    let app_info = t.child("appInfo");
    let first_media = c.child("mediaList").child("media");
    let ctx = ShareContext {
        app_name: first_str(&[app_info], &["appName"])
            .or_else(|| non_empty(t.str("sourceNickName"))),
        app_id: first_str(&[app_info], &["id"]),
        base_web_url: first_url(&[c], &["contentUrl", "url"]),
        base_cover: first_url(
            &[first_media, c],
            &["coverUrl", "thumbUrl", "thumb", "songalbumurl"],
        ),
    };
    if let Some(card) = parse_channels_or_ting(c, first_media, content_type, &ctx) {
        return Some(card);
    }
    if let Some(card) = parse_music(t, c, first_media, content_type, &ctx) {
        return Some(card);
    }
    let weapp = t.child("weappInfo");
    if content_type == CONTENT_MINI_PROGRAM || weapp.present() {
        let mut s = ctx.make(
            MomentRichShareKind::MiniProgram,
            first_str(&[c], &["title"]),
            ctx.app_name
                .clone()
                .or_else(|| first_str(&[weapp], &["appUserName"])),
        );
        s.subtitle = first_str(&[c, weapp], &["description", "pagePath"]);
        s.app_id = first_str(&[weapp], &["appUserName"]).or(s.app_id);
        return Some(s);
    }
    let lite = t.child("liteApp");
    if content_type == CONTENT_LITE_APP || lite.present() {
        let mut s = ctx.make(
            MomentRichShareKind::LiteApp,
            first_str(&[c], &["title"]),
            None,
        );
        s.subtitle = first_str(&[c, lite], &["description", "path"]);
        s.app_id = first_str(&[lite], &["appId", "liteAppId"]).or(s.app_id);
        return Some(s);
    }
    let note = c.child("noteinfo");
    if content_type == CONTENT_NOTE || note.present() {
        let mut s = ctx.make(
            MomentRichShareKind::Note,
            first_str(&[c], &["title"]),
            first_str(&[note], &["noteauthor"]),
        );
        s.subtitle = first_str(
            &[c, note.child("datalist").child("dataitem")],
            &["description", "datadesc"],
        );
        return Some(s);
    }
    if matches!(
        content_type,
        CONTENT_CHANNELS_ACCOUNT | CONTENT_CHANNELS_TOPIC | CONTENT_CHANNELS_SHOP
    ) {
        return Some(ctx.make(
            MomentRichShareKind::ChannelsOther,
            first_str(&[c], &["title"]),
            None,
        ));
    }
    (content_type == CONTENT_VIDEO_LINK).then(|| {
        ctx.make(
            MomentRichShareKind::VideoLink,
            first_str(&[c, first_media], &["title"]),
            None,
        )
    })
}
