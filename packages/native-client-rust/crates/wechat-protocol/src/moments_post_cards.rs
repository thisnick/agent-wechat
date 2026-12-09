//! Rich post kinds: content the official Linux 4.1.13.26 client shares to
//! Moments from its web view, its Channels player and Favorites, as its post
//! serializer writes them.
//!
//! Each kind fills the slots that serializer has: the attribution elements,
//! an optional `<finderFeed>` or `<finderLive>` before `<contentStyle>`, the
//! title and `<contentUrl>`, the uploaded covers in `<mediaList>`, an optional
//! `<mmreadershare>` or `<noteinfo>` after it, and `<appInfo>` and
//! `<liteApp>` after `<ContentObject>`. Every shared kind is written with
//! `<contentDescScene>3</contentDescScene>`.
//!
//! The official client publishes no music, music share, Ting, Mini Program or
//! Channels long video post, so none is built here.
use super::{PostMedia, RawXml};
use anyhow::{ensure, Result};

/// `<contentDescScene>` of a post shared from other content.
pub(super) const SHARED_SCENE: &str = "3";
/// `<title>` of a Channels post: the official client's notice for clients
/// that can't show it. Its string table also has a wording that says WeChat
/// instead of 微信; which of the two it writes is not determined.
pub const CHANNELS_POST_TITLE: &str = "当前微信版本不支持展示该内容，请升级至最新版本。";
/// `<contentUrl>` of a Channels post, the official client's upgrade page.
pub const CHANNELS_POST_URL: &str =
    "https://support.weixin.qq.com/security/readtemplate?t=w_security_center_website/upgrade";
/// `publicBrandContactType` of a public photo account, whose photo-set
/// articles name the account in `<publicPhotoAccountUserName>` instead.
pub const PUBLIC_PHOTO_ACCOUNT_BRAND: u32 = 6;
/// Most items a shared note may carry here. The official client sets no
/// limit of its own.
pub const MAX_NOTE_ITEMS: usize = 200;
/// The scalar children of a note item (`<dataitem>`), in the order the
/// official serializer writes them. Nested records are not built here.
pub const NOTE_ITEM_FIELDS: &[&str] = &[
    "datafmt",
    "appid",
    "brandid",
    "link",
    "sourcename",
    "sourcedesc",
    "sourceheadurl",
    "sourcetime",
    "datatitle",
    "datadesc",
    "thumbsourcepath",
    "thumbsize",
    "cdndataurl",
    "cdndatakey",
    "filetype",
    "thumbfiletype",
    "cdnthumburl",
    "cdnthumbkey",
    "tpdataurl",
    "tpthumburl",
    "tpaeskey",
    "tpauthkey",
    "tpthumbaeskey",
    "datasourcepath",
    "head256md5",
    "fullmd5",
    "thumbhead256md5",
    "thumbfullmd5",
    "datasize",
    "cdnencryver",
    "duration",
    "streamweburl",
    "streamdataurl",
    "streamlowbandurl",
    "srcMsgLocalid",
];
const MAX_FIELD_BYTES: usize = 4096;

/// A shared web page or Official Account article (`contentStyle` 3, the
/// official composer type 2): its title, address and attribution, and
/// optionally its cover as uploaded to the Moments CDN.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostLink {
    /// `<title>`; not empty.
    pub title: String,
    /// `<contentUrl>`, the page's address.
    pub url: String,
    /// `<sourceUserName>`: the article's Official Account (`gh_…`); empty for
    /// a web page.
    pub source_username: String,
    /// `<sourceNickName>`: the account's name; empty for a web page.
    pub source_nickname: String,
    /// `<publicBrandContactType>`, written when not 0.
    pub brand_contact_type: u32,
    /// `<appInfo><id>`, the sharing app's ID; no `<appInfo>` when empty.
    pub app_id: String,
    /// The uploaded cover, the one `<media>`.
    pub cover: Option<PostMedia>,
}

/// An Official Account photo-set article (`contentStyle` 3 with
/// `<mmreadershare>`, the official composer type 5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostPhotoArticle {
    /// The title, address, attribution and article cover, as for a link.
    pub link: PostLink,
    /// The photo set's cover as uploaded, the last `<media>`.
    pub photo_cover: PostMedia,
    /// `<mmreadershare><piccount>`, the number of photos; not 0.
    pub photo_count: u32,
}

/// One video or photo of a Channels post (`<finderFeed><mediaList><media>`),
/// its values as the Channels player gave them. An empty value is left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostChannelsMedia {
    /// `<mediaType>`.
    pub media_type: String,
    /// `<url>`.
    pub url: String,
    /// `<thumbUrl>`.
    pub thumb_url: String,
    /// `<width>`.
    pub width: String,
    /// `<height>`.
    pub height: String,
    /// `<coverUrl>`.
    pub cover_url: String,
    /// `<fullCoverUrl>`.
    pub full_cover_url: String,
    /// `<videoPlayDuration>`.
    pub video_play_duration: String,
}

/// A shared Channels post (`contentStyle` 28, `<finderFeed>`, the official
/// composer type 3). Nothing is uploaded: its addresses are kept as given.
/// An empty value is left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostChannelsVideo {
    /// `<objectId>`; not empty.
    pub object_id: String,
    /// `<objectNonceId>`; not empty.
    pub object_nonce_id: String,
    /// `<feedType>`.
    pub feed_type: String,
    /// `<nickname>`, the author's Channels name.
    pub nickname: String,
    /// `<avatar>`.
    pub avatar: String,
    /// `<desc>`.
    pub desc: String,
    /// `<mediaCount>`.
    pub media_count: String,
    /// `<liveId>`.
    pub live_id: String,
    /// `<username>`, the author's Channels ID.
    pub username: String,
    /// `<bizUsername>`.
    pub biz_username: String,
    /// `<authIconType>`, always written.
    pub auth_icon_type: i64,
    /// `<authIconUrl>`.
    pub auth_icon_url: String,
    /// `<mediaList>`.
    pub media: Vec<PostChannelsMedia>,
}

/// A shared Channels live stream (`contentStyle` 34, `<finderLive>`, the
/// official composer type 4). Nothing is uploaded. An empty value is left
/// out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostChannelsLive {
    /// `<finderLiveID>`; not empty.
    pub live_id: String,
    /// `<finderUsername>`, the host's Channels ID; not empty.
    pub username: String,
    /// `<finderObjectID>`; not empty.
    pub object_id: String,
    /// `<finderNonceID>`; not empty.
    pub nonce_id: String,
    /// The cover, written as `<coverUrl>` and again as `<media><coverUrl>`.
    pub cover_url: String,
    /// `<nickname>`.
    pub nickname: String,
    /// `<headUrl>`.
    pub head_url: String,
    /// `<desc>`.
    pub desc: String,
    /// `<liveStatus>`.
    pub live_status: String,
    /// `<authIconUrl>`.
    pub auth_icon_url: String,
    /// `<media><width>`, always written.
    pub width: i32,
    /// `<media><height>`, always written.
    pub height: i32,
}

/// A shared LiteApp page (`contentStyle` 41, `<liteApp>`, the official
/// composer type 2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostLiteApp {
    /// `<title>`; not empty.
    pub title: String,
    /// `<contentUrl>`, the page's web address; left out when empty.
    pub url: String,
    /// `<appInfo><id>`; no `<appInfo>` when empty.
    pub app_id: String,
    /// `<liteApp><appId>`; not empty.
    pub lite_app_id: String,
    /// `<liteApp><path>`, always written.
    pub path: String,
    /// `<liteApp><query>`, always written.
    pub query: String,
    /// `<liteApp><source>`, left out when empty.
    pub source: String,
    /// `<liteApp><minversion>`, left out when empty.
    pub min_version: String,
    /// The uploaded cover, the one `<media>`.
    pub cover: Option<PostMedia>,
}

/// One item of a shared note (`<dataitem>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostNoteItem {
    /// The `datatype` attribute.
    pub data_type: i32,
    /// The `dataid` attribute; left out when empty.
    pub data_id: String,
    /// The `datasourceid` attribute; left out when empty.
    pub data_source_id: String,
    /// The `htmlid` attribute; left out when empty.
    pub html_id: String,
    /// Child elements by name, each one of [`NOTE_ITEM_FIELDS`] at most once;
    /// written in that list's order, empty ones left out.
    pub fields: Vec<(String, String)>,
}

/// A note shared from Favorites (`contentStyle` 26, `<noteinfo>`, the
/// official composer type 2). Its items keep their Favorites CDN addresses;
/// only the card's cover is uploaded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostNote {
    /// `<title>`; not empty.
    pub title: String,
    /// `<noteauthor>`.
    pub author: String,
    /// `<noteeditor>`.
    pub editor: String,
    /// `<edittime>`, always written.
    pub edit_time: i64,
    /// `<editusr>`.
    pub edit_user: String,
    /// `<favlocalid>`, the note's Favorites ID, always written.
    pub favorite_id: u64,
    /// The items, written in `<datalist count>`.
    pub items: Vec<PostNoteItem>,
    /// The uploaded cover, the one `<media>`.
    pub cover: Option<PostMedia>,
}

impl PostLink {
    /// A link to `url` titled `title`, with no attribution or cover.
    pub fn new(title: String, url: String) -> Self {
        Self {
            title,
            url,
            ..Self::default()
        }
    }
}

impl PostPhotoArticle {
    /// A photo-set article: `link` with its photo-set cover and photo count.
    pub fn new(link: PostLink, photo_cover: PostMedia, photo_count: u32) -> Self {
        Self {
            link,
            photo_cover,
            photo_count,
        }
    }
}

impl PostChannelsMedia {
    /// A Channels media item with no values; set the fields to fill it.
    pub fn new() -> Self {
        Self::default()
    }
}

impl PostChannelsVideo {
    /// A Channels post by its object and nonce IDs.
    pub fn new(object_id: String, object_nonce_id: String) -> Self {
        Self {
            object_id,
            object_nonce_id,
            ..Self::default()
        }
    }
}

impl PostChannelsLive {
    /// A Channels live stream by its live ID, host, object and nonce IDs.
    pub fn new(live_id: String, username: String, object_id: String, nonce_id: String) -> Self {
        Self {
            live_id,
            username,
            object_id,
            nonce_id,
            ..Self::default()
        }
    }
}

impl PostLiteApp {
    /// A LiteApp page titled `title`, of LiteApp `lite_app_id`.
    pub fn new(title: String, lite_app_id: String) -> Self {
        Self {
            title,
            lite_app_id,
            ..Self::default()
        }
    }
}

impl PostNoteItem {
    /// An item of `data_type` with no attributes or fields.
    pub fn new(data_type: i32) -> Self {
        Self {
            data_type,
            ..Self::default()
        }
    }
}

impl PostNote {
    /// A note titled `title`, its Favorites ID and items.
    pub fn new(title: String, favorite_id: u64, items: Vec<PostNoteItem>) -> Self {
        Self {
            title,
            favorite_id,
            items,
            ..Self::default()
        }
    }
}

/// An address, ID or other value with no control character.
fn field(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}

/// Free text (a title, name or description): tab, line feed and carriage
/// return are kept, as the official serializer writes them; other control
/// characters are refused.
fn text_field(value: &str, max: usize) -> bool {
    value.len() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
}

/// A web address: `http://` or `https://` with a host and no sign-in part, as
/// the chat link card checks it.
fn address(value: &str) -> bool {
    field(value, super::MAX_URL_BYTES)
        && (value.starts_with("https://") || value.starts_with("http://"))
        && crate::media::validate_shared_link_url(value).is_ok()
}

fn check_link(link: &PostLink) -> Result<()> {
    ensure!(
        !link.title.is_empty() && text_field(&link.title, MAX_FIELD_BYTES),
        "Moments post title missing or invalid"
    );
    ensure!(address(&link.url), "Moments post address invalid");
    ensure!(
        field(&link.source_username, super::MAX_IDENTITY_BYTES)
            && field(&link.app_id, super::MAX_IDENTITY_BYTES)
            && text_field(&link.source_nickname, super::MAX_IDENTITY_BYTES),
        "Moments post attribution invalid"
    );
    Ok(())
}

fn check_strings(values: &[&String]) -> Result<()> {
    for value in values {
        ensure!(
            field(value, MAX_FIELD_BYTES),
            "Moments post card value invalid"
        );
    }
    Ok(())
}

fn check_texts(values: &[&String]) -> Result<()> {
    for value in values {
        ensure!(
            text_field(value, MAX_FIELD_BYTES),
            "Moments post card text invalid"
        );
    }
    Ok(())
}

fn check_channels(feed: &PostChannelsVideo) -> Result<()> {
    ensure!(
        !feed.object_id.is_empty() && !feed.object_nonce_id.is_empty(),
        "Moments post Channels IDs missing"
    );
    check_strings(&[
        &feed.object_id,
        &feed.object_nonce_id,
        &feed.feed_type,
        &feed.avatar,
        &feed.media_count,
        &feed.live_id,
        &feed.username,
        &feed.biz_username,
        &feed.auth_icon_url,
    ])?;
    check_texts(&[&feed.nickname, &feed.desc])?;
    ensure!(
        feed.media.len() <= 32,
        "Moments post Channels media too many"
    );
    for m in &feed.media {
        check_strings(&[
            &m.media_type,
            &m.url,
            &m.thumb_url,
            &m.width,
            &m.height,
            &m.cover_url,
            &m.full_cover_url,
            &m.video_play_duration,
        ])?;
    }
    Ok(())
}

fn check_live(live: &PostChannelsLive) -> Result<()> {
    ensure!(
        !live.live_id.is_empty()
            && !live.username.is_empty()
            && !live.object_id.is_empty()
            && !live.nonce_id.is_empty(),
        "Moments post Channels live IDs missing"
    );
    check_strings(&[
        &live.live_id,
        &live.username,
        &live.object_id,
        &live.nonce_id,
        &live.cover_url,
        &live.head_url,
        &live.live_status,
        &live.auth_icon_url,
    ])?;
    check_texts(&[&live.nickname, &live.desc])
}

fn check_lite_app(lite: &PostLiteApp) -> Result<()> {
    ensure!(
        !lite.title.is_empty() && !lite.lite_app_id.is_empty(),
        "Moments post LiteApp title or ID missing"
    );
    ensure!(
        lite.url.is_empty() || address(&lite.url),
        "Moments post address invalid"
    );
    check_texts(&[&lite.title])?;
    check_strings(&[
        &lite.app_id,
        &lite.lite_app_id,
        &lite.path,
        &lite.query,
        &lite.source,
        &lite.min_version,
    ])
}

fn check_note(note: &PostNote) -> Result<()> {
    ensure!(!note.title.is_empty(), "Moments post note title missing");
    ensure!(
        note.items.len() <= MAX_NOTE_ITEMS,
        "Moments post note has too many items"
    );
    check_texts(&[&note.title, &note.author, &note.editor])?;
    check_strings(&[&note.edit_user])?;
    for item in &note.items {
        check_strings(&[&item.data_id, &item.data_source_id, &item.html_id])?;
        let mut seen = std::collections::BTreeSet::new();
        for (name, value) in &item.fields {
            ensure!(
                NOTE_ITEM_FIELDS.contains(&name.as_str()) && seen.insert(name),
                "Moments post note item field not allowed"
            );
            // Item values include free text (`datadesc`, `datatitle`).
            ensure!(
                text_field(value, MAX_FIELD_BYTES),
                "Moments post card value invalid"
            );
        }
    }
    Ok(())
}

/// What a rich kind holds, for the shared serializer.
#[derive(Clone, Copy)]
pub(super) enum Card<'a> {
    Link(&'a PostLink),
    PhotoArticle(&'a PostPhotoArticle),
    ChannelsVideo(&'a PostChannelsVideo),
    ChannelsLive(&'a PostChannelsLive),
    LiteApp(&'a PostLiteApp),
    Note(&'a PostNote),
}

impl<'a> Card<'a> {
    pub(super) fn check(self) -> Result<()> {
        match self {
            Self::Link(link) => check_link(link),
            Self::PhotoArticle(article) => {
                check_link(&article.link)?;
                ensure!(article.photo_count != 0, "Moments post photo count missing");
                Ok(())
            }
            Self::ChannelsVideo(feed) => check_channels(feed),
            Self::ChannelsLive(live) => check_live(live),
            Self::LiteApp(lite) => check_lite_app(lite),
            Self::Note(note) => check_note(note),
        }
    }

    /// The four attribution elements (`sourceUserName`, `sourceNickName`,
    /// `publicPhotoAccountUserName`, `publicPhotoAccountNickName`) and
    /// `publicBrandContactType`.
    pub(super) fn attribution(self) -> ([&'a str; 4], u32) {
        match self {
            Self::Link(link) => (
                [&link.source_username, &link.source_nickname, "", ""],
                link.brand_contact_type,
            ),
            Self::PhotoArticle(PostPhotoArticle { link, .. }) => {
                let (user, nick) = (link.source_username.as_str(), link.source_nickname.as_str());
                let names = if link.brand_contact_type == PUBLIC_PHOTO_ACCOUNT_BRAND {
                    ["", "", user, nick]
                } else {
                    [user, nick, "", ""]
                };
                (names, link.brand_contact_type)
            }
            _ => (["", "", "", ""], 0),
        }
    }

    /// `<title>` and `<contentUrl>` (left out when empty).
    pub(super) fn title_and_url(self) -> (&'a str, &'a str) {
        match self {
            Self::Link(link) | Self::PhotoArticle(PostPhotoArticle { link, .. }) => {
                (&link.title, &link.url)
            }
            Self::ChannelsVideo(_) | Self::ChannelsLive(_) => {
                (CHANNELS_POST_TITLE, CHANNELS_POST_URL)
            }
            Self::LiteApp(lite) => (&lite.title, &lite.url),
            Self::Note(note) => (&note.title, ""),
        }
    }

    /// The uploaded covers, in `<mediaList>` order.
    pub(super) fn covers(self) -> Vec<&'a PostMedia> {
        match self {
            Self::Link(PostLink { cover, .. })
            | Self::LiteApp(PostLiteApp { cover, .. })
            | Self::Note(PostNote { cover, .. }) => cover.iter().collect(),
            Self::PhotoArticle(article) => article
                .link
                .cover
                .iter()
                .chain(std::iter::once(&article.photo_cover))
                .collect(),
            Self::ChannelsVideo(_) | Self::ChannelsLive(_) => vec![],
        }
    }

    /// The subtree written before `<contentStyle>`.
    pub(super) fn write_before_style(self, x: &mut RawXml) {
        match self {
            Self::ChannelsVideo(feed) => write_finder_feed(x, feed),
            Self::ChannelsLive(live) => write_finder_live(x, live),
            _ => {}
        }
    }

    /// The subtree written after `<mediaList>`.
    pub(super) fn write_after_media(self, x: &mut RawXml) {
        match self {
            Self::PhotoArticle(article) => write_reader_share(x, article.photo_count),
            Self::Note(note) => write_note(x, note),
            _ => {}
        }
    }

    /// `<appInfo>` and `<liteApp>`, after `<ContentObject>`.
    pub(super) fn write_after_object(self, x: &mut RawXml) {
        let app_id = match self {
            Self::Link(link) | Self::PhotoArticle(PostPhotoArticle { link, .. }) => &link.app_id,
            Self::LiteApp(lite) => &lite.app_id,
            _ => "",
        };
        if !app_id.is_empty() {
            x.out.push_str("<appInfo>");
            x.element("id", &[], app_id);
            x.element("isForceUpdate", &[], "0");
            x.element("clickable", &[], "0");
            x.out.push_str("</appInfo>");
        }
        if let Self::LiteApp(lite) = self {
            x.out.push_str("<liteApp>");
            x.element("appId", &[], &lite.lite_app_id);
            x.element("path", &[], &lite.path);
            x.element("query", &[], &lite.query);
            x.element_if("source", &lite.source);
            x.element_if("minversion", &lite.min_version);
            x.out.push_str("</liteApp>");
        }
    }
}

fn write_finder_feed(x: &mut RawXml, feed: &PostChannelsVideo) {
    x.out.push_str("<finderFeed>");
    x.element_if("objectId", &feed.object_id);
    x.element_if("objectNonceId", &feed.object_nonce_id);
    x.element_if("feedType", &feed.feed_type);
    x.element_if("nickname", &feed.nickname);
    x.element_if("avatar", &feed.avatar);
    x.element_if("desc", &feed.desc);
    x.element_if("mediaCount", &feed.media_count);
    x.element_if("liveId", &feed.live_id);
    x.element_if("username", &feed.username);
    x.element_if("bizUsername", &feed.biz_username);
    x.element("authIconType", &[], &feed.auth_icon_type.to_string());
    x.element_if("authIconUrl", &feed.auth_icon_url);
    if feed.media.is_empty() {
        x.empty("mediaList", &[]);
    } else {
        x.out.push_str("<mediaList>");
        for m in &feed.media {
            x.out.push_str("<media>");
            x.element_if("mediaType", &m.media_type);
            x.element_if("url", &m.url);
            x.element_if("thumbUrl", &m.thumb_url);
            x.element_if("width", &m.width);
            x.element_if("height", &m.height);
            x.element_if("coverUrl", &m.cover_url);
            x.element_if("fullCoverUrl", &m.full_cover_url);
            x.element_if("videoPlayDuration", &m.video_play_duration);
            x.out.push_str("</media>");
        }
        x.out.push_str("</mediaList>");
    }
    x.out.push_str("</finderFeed>");
}

fn write_finder_live(x: &mut RawXml, live: &PostChannelsLive) {
    x.out.push_str("<finderLive>");
    x.element_if("finderLiveID", &live.live_id);
    x.element_if("finderUsername", &live.username);
    x.element_if("finderObjectID", &live.object_id);
    x.element_if("finderNonceID", &live.nonce_id);
    x.element_if("coverUrl", &live.cover_url);
    x.element_if("nickname", &live.nickname);
    x.element_if("headUrl", &live.head_url);
    x.element_if("desc", &live.desc);
    x.element_if("liveStatus", &live.live_status);
    x.element_if("authIconUrl", &live.auth_icon_url);
    x.out.push_str("<media>");
    x.element_if("coverUrl", &live.cover_url);
    x.element("width", &[], &live.width.to_string());
    x.element("height", &[], &live.height.to_string());
    x.out.push_str("</media></finderLive>");
}

/// The official photo-set composer sets only the item type 8 and the photo
/// count; every other value is written as 0 or empty.
fn write_reader_share(x: &mut RawXml, photo_count: u32) {
    x.out.push_str("<mmreadershare>");
    x.element("itemshowtype", &[], "8");
    for name in ["nativepage", "duration", "width", "height", "funcflag"] {
        x.element(name, &[], "0");
    }
    x.element("cover_pic_image_url", &[], "");
    x.element("cover_pic_image_local_path", &[], "");
    x.element("piccount", &[], &photo_count.to_string());
    for name in ["cover_pic_width", "cover_pic_height", "ispaysubscribe"] {
        x.element(name, &[], "0");
    }
    x.out.push_str("</mmreadershare>");
}

fn write_note(x: &mut RawXml, note: &PostNote) {
    x.out.push_str("<noteinfo>");
    x.element_if("noteauthor", &note.author);
    x.element_if("noteeditor", &note.editor);
    x.element("edittime", &[], &note.edit_time.to_string());
    x.element_if("editusr", &note.edit_user);
    x.element("favlocalid", &[], &note.favorite_id.to_string());
    let count = [("count", note.items.len().to_string())];
    if note.items.is_empty() {
        x.empty("datalist", &count);
    } else {
        x.open("datalist", &count);
        for item in &note.items {
            let mut attributes = vec![("datatype", item.data_type.to_string())];
            for (name, value) in [
                ("dataid", &item.data_id),
                ("datasourceid", &item.data_source_id),
                ("htmlid", &item.html_id),
            ] {
                if !value.is_empty() {
                    attributes.push((name, value.clone()));
                }
            }
            let fields: Vec<(&str, &str)> = NOTE_ITEM_FIELDS
                .iter()
                .filter_map(|name| {
                    item.fields
                        .iter()
                        .find(|(field, value)| field == name && !value.is_empty())
                        .map(|(_, value)| (*name, value.as_str()))
                })
                .collect();
            if fields.is_empty() {
                x.empty("dataitem", &attributes);
                continue;
            }
            x.open("dataitem", &attributes);
            for (name, value) in fields {
                x.element(name, &[], value);
            }
            x.close("dataitem");
        }
        x.close("datalist");
    }
    x.out.push_str("</noteinfo>");
}
