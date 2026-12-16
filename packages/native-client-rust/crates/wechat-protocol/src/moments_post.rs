//! Posting to Moments: the post XML (`<TimelineObject>`) and the post request
//! (CGI 209 `mmsnspost`) as the official Linux 4.1.13.26 client sends them.
//!
//! The post XML has its own serializer in that client, separate from the one
//! that stores posts: raw pugixml output (no declaration, no whitespace
//! between tags), every scalar element written even when empty, `<id>0</id>`
//! for the not yet assigned post ID, and per photo or video one `<media>` with
//! the upload's addresses. It never carries a location, mentions or a
//! visibility list; those go in the request's own fields.
//!
//! The request sets only the fields that client sets. Its device report
//! (field 28) is never sent: the official client also leaves it out when its
//! builder returns nothing. The client sends a post once, with no automatic
//! retry; a lost reply leaves the outcome unknown.
use super::object::{Message, SnsObject};
use crate::{protobuf as p, AccountState};
use anyhow::{ensure, Context, Result};
use cards::Card;
pub use cards::{
    PostChannelsLive, PostChannelsMedia, PostChannelsVideo, PostLink, PostLiteApp, PostNote,
    PostNoteItem, PostPhotoArticle, CHANNELS_POST_TITLE, CHANNELS_POST_URL, MAX_NOTE_ITEMS,
    NOTE_ITEM_FIELDS, PUBLIC_PHOTO_ACCOUNT_BRAND,
};

#[path = "moments_post_cards.rs"]
mod cards;

/// CGI number of the post request (`mmsnspost`).
pub const POST_CGI: u16 = 209;
/// Path of the post request.
pub const POST_PATH: &str = "/cgi-bin/micromsg-bin/mmsnspost";
/// Most photos in one post, as the official client allows.
pub const MAX_POST_PHOTOS: usize = 9;
/// Most people one post mentions, as the official client allows.
pub const MAX_POST_MENTIONS: usize = 10;
/// Most users or contact tags in one visibility list accepted here. The
/// official client sets no limit of its own.
pub const MAX_POST_AUDIENCE: usize = 5000;
/// Largest post text accepted here. The official client sets no limit of its
/// own; the server enforces one.
pub const MAX_POST_TEXT_BYTES: usize = 64 * 1024;
const MAX_URL_BYTES: usize = 4096;
const MAX_IDENTITY_BYTES: usize = 256;

/// The declared code a reply that cannot be decoded is raised with.
const REPLY_INVALID: &str = "moments_reply_invalid";

/// `<media><type>` of a photo in a post.
pub const POST_MEDIA_PHOTO: u32 = 2;
/// `<media><type>` of a video in a post.
pub const POST_MEDIA_VIDEO: u32 = 6;

/// What a post holds, and its photos or video as uploaded.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PostContent {
    /// Text only (`contentStyle` 2).
    Text,
    /// One to nine photos (`contentStyle` 1, each `<media>` type 2).
    Photos(Vec<PostMedia>),
    /// One video (`contentStyle` 15, `<media>` type 6).
    Video(PostMedia),
    /// A shared web page or Official Account article (`contentStyle` 3).
    Link(PostLink),
    /// An Official Account photo-set article (`contentStyle` 3 with
    /// `<mmreadershare>`).
    PhotoArticle(PostPhotoArticle),
    /// A shared Channels post (`contentStyle` 28).
    ChannelsVideo(PostChannelsVideo),
    /// A shared Channels live stream (`contentStyle` 34).
    ChannelsLive(PostChannelsLive),
    /// A shared LiteApp page (`contentStyle` 41).
    LiteApp(PostLiteApp),
    /// A note shared from Favorites (`contentStyle` 26).
    Note(PostNote),
    /// A Moments album cover photo (`contentStyle` 7, `postFrom` 1, two
    /// `<media>` entries: preview thumb first and full cover second).
    Cover {
        /// Preview/banner image (`media[0]`, referenced by `SnsBGImgID`).
        thumb: PostMedia,
        /// Full-resolution cover image (`media[1]`).
        cover: PostMedia,
        /// Vertical crop offset scaled by 10,000 (`<snsCoverOffset>`).
        offset: i32,
    },
}

impl PostContent {
    /// The post XML's `<contentStyle>`.
    pub fn content_style(&self) -> u32 {
        match self {
            Self::Text => 2,
            Self::Photos(_) => 1,
            Self::Video(_) => 15,
            Self::Link(_) | Self::PhotoArticle(_) => 3,
            Self::ChannelsVideo(_) => 28,
            Self::ChannelsLive(_) => 34,
            Self::LiteApp(_) => 41,
            Self::Note(_) => 26,
            Self::Cover { .. } => 7,
        }
    }

    /// The official composer's type, part of the client ID: 1 for the text
    /// composer, 0 for the photo and video composer, 2 for a shared link,
    /// article, LiteApp page or note, 3 for a Channels post, 4 for a Channels
    /// live stream and 5 for a photo-set article.
    pub fn ui_type(&self) -> u32 {
        match self {
            Self::Text => 1,
            Self::Photos(_) | Self::Video(_) | Self::Cover { .. } => 0,
            Self::Link(_) | Self::LiteApp(_) | Self::Note(_) => 2,
            Self::ChannelsVideo(_) => 3,
            Self::ChannelsLive(_) => 4,
            Self::PhotoArticle(_) => 5,
        }
    }

    fn card(&self) -> Option<Card<'_>> {
        Some(match self {
            Self::Text | Self::Photos(_) | Self::Video(_) | Self::Cover { .. } => return None,
            Self::Link(link) => Card::Link(link),
            Self::PhotoArticle(article) => Card::PhotoArticle(article),
            Self::ChannelsVideo(feed) => Card::ChannelsVideo(feed),
            Self::ChannelsLive(live) => Card::ChannelsLive(live),
            Self::LiteApp(lite) => Card::LiteApp(lite),
            Self::Note(note) => Card::Note(note),
        })
    }

    /// The `<media>` type and items: photos, the video, or a card's
    /// uploaded covers (photos).
    fn media(&self) -> (u32, Vec<&PostMedia>) {
        match self {
            Self::Text => (0, vec![]),
            Self::Photos(media) => (POST_MEDIA_PHOTO, media.iter().collect()),
            Self::Video(media) => (POST_MEDIA_VIDEO, vec![media]),
            Self::Cover { thumb, cover, .. } => (POST_MEDIA_PHOTO, vec![thumb, cover]),
            _ => (
                POST_MEDIA_PHOTO,
                self.card().map(Card::covers).unwrap_or_default(),
            ),
        }
    }
}

/// One uploaded photo or video as the post XML names it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostMedia {
    /// The upload's file address (`fileurl`), the `<url>` text.
    pub url: String,
    /// The upload's thumbnail address (`thumburl`), the `<thumb>` text. The
    /// official client leaves out a `<media>` without one; here the post is
    /// refused instead.
    pub thumb_url: String,
    /// Lowercase hex MD5 of the uploaded file, written as `<url md5>` for a
    /// video only.
    pub md5: String,
    /// Width in pixels of the uploaded photo or video.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Size in bytes of the uploaded file (`<size totalSize>`).
    pub total_size: u64,
}

/// The post as its XML describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostObject {
    /// This account's WeChat ID (`<username>`).
    pub username: String,
    /// Creation time in Unix seconds (`<createTime>`).
    pub create_time: u32,
    /// Post text (`<contentDesc>`); may be empty for photos or a video.
    pub text: String,
    /// What the post holds.
    pub content: PostContent,
}

/// Who may see a post: the official composer's four choices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PostVisibility {
    /// Everyone who may see this account's Moments (mode 1, the default).
    #[default]
    Everyone,
    /// Only this account (mode 2): `<private>1</private>` and `Privacy` 1.
    /// The official composer allows no mentions with it.
    OnlyMe,
    /// Only these users and the contacts with these tags (mode 3).
    VisibleTo {
        /// WeChat IDs.
        users: Vec<String>,
        /// Contact tag IDs; 0 is never sent.
        tags: Vec<u32>,
    },
    /// Everyone but these users and the contacts with these tags (mode 4).
    HiddenFrom {
        /// WeChat IDs.
        users: Vec<String>,
        /// Contact tag IDs; 0 is never sent.
        tags: Vec<u32>,
    },
}

impl PostMedia {
    /// An uploaded photo or video: its file and thumbnail addresses, the
    /// file's MD5, its width and height in pixels and its size in bytes.
    pub fn new(
        url: String,
        thumb_url: String,
        md5: String,
        (width, height): (u32, u32),
        total_size: u64,
    ) -> Self {
        Self {
            url,
            thumb_url,
            md5,
            width,
            height,
            total_size,
        }
    }
}

impl PostObject {
    /// A post by `username`, created at `create_time`, with its text and
    /// content.
    pub fn new(username: String, create_time: u32, text: String, content: PostContent) -> Self {
        Self {
            username,
            create_time,
            text,
            content,
        }
    }
}

impl PostRequest {
    /// A request for `object` under `client_id`, with who may see it and who
    /// it mentions.
    pub fn new(
        object: PostObject,
        client_id: String,
        visibility: PostVisibility,
        mentions: Vec<String>,
    ) -> Self {
        Self {
            object,
            client_id,
            visibility,
            mentions,
        }
    }
}

impl PostVisibility {
    fn private(&self) -> bool {
        matches!(self, Self::OnlyMe)
    }
}

/// One post request (`SnsPostRequest`, CGI 209).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostRequest {
    /// The post.
    pub object: PostObject,
    /// The client ID (field 7), see [`post_client_id`]. Keep it with the post
    /// before sending.
    pub client_id: String,
    /// Who may see the post.
    pub visibility: PostVisibility,
    /// WeChat IDs of the people the post mentions (fields 3 and 4), at most
    /// [`MAX_POST_MENTIONS`]; none for [`PostVisibility::OnlyMe`].
    pub mentions: Vec<String>,
}

/// A post's client ID: the lowercase hex MD5 of
/// `publish_<time>_<ui type>`, where the official client takes the time (in
/// Unix seconds) when its composer opens and the type from
/// [`PostContent::ui_type`].
pub fn post_client_id(time: u32, content: &PostContent) -> String {
    let text = format!("publish_{time}_{}", content.ui_type());
    hex::encode(crate::crypto::md5(text.as_bytes()))
}

/// pugixml's raw output, as the official client's post serializer uses it.
#[derive(Default)]
struct RawXml {
    out: String,
}

impl RawXml {
    /// PCDATA: `&`, `<` and `>` escaped, and control characters other than
    /// tab, line feed and carriage return written as two-digit references.
    fn text(&mut self, value: &str) {
        for c in value.chars() {
            match c {
                '&' => self.out.push_str("&amp;"),
                '<' => self.out.push_str("&lt;"),
                '>' => self.out.push_str("&gt;"),
                '\t' | '\n' | '\r' => self.out.push(c),
                c if (c as u32) < 0x20 => self.out.push_str(&format!("&#{:02};", c as u32)),
                c => self.out.push(c),
            }
        }
    }

    /// An attribute value: `&`, `<` and `"` escaped, and every control
    /// character written as a two-digit reference.
    fn attribute(&mut self, value: &str) {
        for c in value.chars() {
            match c {
                '&' => self.out.push_str("&amp;"),
                '<' => self.out.push_str("&lt;"),
                '"' => self.out.push_str("&quot;"),
                c if (c as u32) < 0x20 => self.out.push_str(&format!("&#{:02};", c as u32)),
                c => self.out.push(c),
            }
        }
    }

    fn open(&mut self, name: &str, attributes: &[(&str, String)]) {
        self.out.push('<');
        self.out.push_str(name);
        for (key, value) in attributes {
            self.out.push(' ');
            self.out.push_str(key);
            self.out.push_str("=\"");
            self.attribute(value);
            self.out.push('"');
        }
        self.out.push('>');
    }

    fn close(&mut self, name: &str) {
        self.out.push_str("</");
        self.out.push_str(name);
        self.out.push('>');
    }

    /// An element whose text was set, empty or not: `<tag>…</tag>`.
    fn element(&mut self, name: &str, attributes: &[(&str, String)], value: &str) {
        self.open(name, attributes);
        self.text(value);
        self.close(name);
    }

    /// An element written only when its value is not empty, as the official
    /// serializer writes its optional strings.
    fn element_if(&mut self, name: &str, value: &str) {
        if !value.is_empty() {
            self.element(name, &[], value);
        }
    }

    /// An element with no child: `<tag a="1"/>`.
    fn empty(&mut self, name: &str, attributes: &[(&str, String)]) {
        self.out.push('<');
        self.out.push_str(name);
        for (key, value) in attributes {
            self.out.push(' ');
            self.out.push_str(key);
            self.out.push_str("=\"");
            self.attribute(value);
            self.out.push('"');
        }
        self.out.push_str("/>");
    }
}

fn check_media(media: &PostMedia) -> Result<()> {
    for url in [&media.url, &media.thumb_url] {
        ensure!(
            !url.is_empty() && url.len() <= MAX_URL_BYTES && !url.chars().any(char::is_control),
            "Moments post media address missing or invalid"
        );
    }
    ensure!(
        media.md5.len() <= 64 && media.md5.bytes().all(|b| b.is_ascii_hexdigit()),
        "Moments post media MD5 invalid"
    );
    Ok(())
}

fn write_media(x: &mut RawXml, kind: u32, media: &PostMedia) {
    let size = [
        ("width", media.width.to_string()),
        ("height", media.height.to_string()),
    ];
    x.out.push_str("<media>");
    x.element("id", &[], "0");
    x.element("type", &[], &kind.to_string());
    x.element("title", &[], "");
    x.element("description", &[], "");
    x.element("private", &[], "0");
    x.element("userData", &[], "");
    x.element("subType", &[], "0");
    // Written for photos too, as the official serializer does.
    x.empty("videoSize", &size);
    let mut url = vec![("type", "1".to_owned())];
    if kind == POST_MEDIA_VIDEO {
        url.push(("md5", media.md5.clone()));
    }
    x.element("url", &url, &media.url);
    x.element("thumb", &[("type", "1".to_owned())], &media.thumb_url);
    if media.width != 0 || media.height != 0 {
        let mut attributes = size.to_vec();
        attributes.push(("totalSize", media.total_size.to_string()));
        x.empty("size", &attributes);
    }
    if kind == POST_MEDIA_VIDEO {
        // The official composer leaves the duration at 0.
        x.element("videoDuration", &[], "0");
    }
    x.out.push_str("</media>");
}

/// The post XML the official Linux client sends as `ObjectDesc` for this
/// post: elements in its serializer's order, `<private>` 1 only for
/// [`PostVisibility::OnlyMe`]. Width and height are written as pugixml writes
/// a float, which for whole pixel counts is the integer. A shared kind is
/// written with `<contentDescScene>` 3, its attribution, its subtrees and its
/// uploaded covers as `<media>` photos.
pub fn post_timeline_object(object: &PostObject, visibility: &PostVisibility) -> Result<String> {
    ensure!(
        !object.username.is_empty() && object.username.len() <= MAX_IDENTITY_BYTES,
        "Moments post author missing"
    );
    ensure!(
        object.text.len() <= MAX_POST_TEXT_BYTES,
        "Moments post text too long"
    );
    let card = object.content.card();
    let (kind, media) = object.content.media();
    match &object.content {
        PostContent::Text => ensure!(!object.text.is_empty(), "Moments post is empty"),
        PostContent::Photos(photos) => ensure!(
            (1..=MAX_POST_PHOTOS).contains(&photos.len()),
            "Moments post photo count invalid"
        ),
        _ => {}
    }
    if let Some(card) = card {
        card.check()?;
    }
    media.iter().copied().try_for_each(check_media)?;
    let mut x = RawXml::default();
    x.out.push_str("<TimelineObject>");
    x.element("id", &[], "0");
    x.element("username", &[], &object.username);
    x.element("createTime", &[], &object.create_time.to_string());
    x.element("contentDesc", &[], &object.text);
    x.element("contentDescShowType", &[], "0");
    let scene = if card.is_some() {
        cards::SHARED_SCENE
    } else {
        "0"
    };
    x.element("contentDescScene", &[], scene);
    let private = if visibility.private() { "1" } else { "0" };
    x.element("private", &[], private);
    let (names, brand) = card.map_or(([""; 4], 0), Card::attribution);
    for (name, value) in [
        "sourceUserName",
        "sourceNickName",
        "publicPhotoAccountUserName",
        "publicPhotoAccountNickName",
    ]
    .into_iter()
    .zip(names)
    {
        x.element(name, &[], value);
    }
    x.element("sightFolded", &[], "0");
    x.element("showFlag", &[], "0");
    if brand != 0 {
        x.element("publicBrandContactType", &[], &brand.to_string());
    }
    if let PostContent::Cover { offset, .. } = &object.content {
        x.element("snsCoverOffset", &[], &offset.to_string());
    }
    x.out.push_str("<ContentObject>");
    if let Some(card) = card {
        card.write_before_style(&mut x);
    }
    x.element(
        "contentStyle",
        &[],
        &object.content.content_style().to_string(),
    );
    let (title, url) = card.map_or(("", ""), Card::title_and_url);
    x.element("title", &[], title);
    x.element("description", &[], "");
    x.element_if("contentUrl", url);
    if media.is_empty() {
        x.empty("mediaList", &[]);
    } else {
        x.out.push_str("<mediaList>");
        for item in media {
            write_media(&mut x, kind, item);
        }
        x.out.push_str("</mediaList>");
    }
    if let Some(card) = card {
        card.write_after_media(&mut x);
    }
    x.out.push_str("</ContentObject>");
    if let Some(card) = card {
        card.write_after_object(&mut x);
    }
    x.out.push_str("</TimelineObject>");
    ensure!(
        x.out.len() <= super::MAX_OBJECT_DESC_BYTES,
        "Moments post XML too long"
    );
    Ok(x.out)
}

fn identities<'a>(values: &'a [String], name: &str) -> Result<&'a [String]> {
    ensure!(
        values.len() <= MAX_POST_AUDIENCE,
        "Moments post {name} list too long"
    );
    for value in values {
        crate::ordinary_identity(value).with_context(|| format!("Moments post {name} invalid"))?;
    }
    Ok(values)
}

/// `count` then one `SKBuiltinString_t` per user, both omitted when empty.
fn user_list(number: u32, count: u32, users: &[String]) -> Vec<Vec<u8>> {
    if users.is_empty() {
        return vec![];
    }
    let mut parts = vec![p::uint(count, users.len() as u64)];
    parts.extend(
        users
            .iter()
            .map(|user| p::bytes(number, &p::bytes(1, user.as_bytes()))),
    );
    parts
}

/// `count` then the nonzero tags as one packed field, both omitted when no
/// tag is left.
fn tag_list(number: u32, count: u32, tags: &[u32]) -> Result<Vec<Vec<u8>>> {
    ensure!(
        tags.len() <= MAX_POST_AUDIENCE,
        "Moments post tag list too long"
    );
    let kept: Vec<u32> = tags.iter().copied().filter(|tag| *tag != 0).collect();
    if kept.is_empty() {
        return Ok(vec![]);
    }
    let packed: Vec<u8> = kept
        .iter()
        .flat_map(|tag| p::varint(u64::from(*tag)))
        .collect();
    Ok(vec![
        p::uint(count, kept.len() as u64),
        p::bytes(number, &packed),
    ])
}

/// Build a post request with the fields the official Linux client sets, in
/// field order: 1 `BaseRequest`, 2 `ObjectDesc` (the post XML), 3 and 4 the
/// mentions, 5 `Privacy`, 6 `SyncFlag` 0, 7 `ClientId`, 9 0, then the hidden-from
/// lists (13, 14, 36, 37) or the visible-to lists (16, 17, 38, 39). Field 28,
/// the device report, is never set.
pub fn post_request(state: &AccountState, request: &PostRequest) -> Result<Vec<u8>> {
    let mentions = identities(&request.mentions, "mention")?;
    ensure!(
        mentions.len() <= MAX_POST_MENTIONS,
        "Moments post mentions too many people"
    );
    ensure!(
        mentions.is_empty() || !request.visibility.private(),
        "Moments post mentions not allowed for only me"
    );
    ensure!(
        request.client_id.len() == 32
            && request
                .client_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "Moments post client ID invalid"
    );
    let xml = post_timeline_object(&request.object, &request.visibility)?;
    let base = crate::wire::base_request(&state.device, state.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base), p::bytes(2, &p::buffer(xml.as_bytes()))];
    parts.extend(user_list(4, 3, mentions));
    parts.extend([
        p::uint(5, u64::from(request.visibility.private())),
        p::uint(6, 0),
        p::bytes(7, request.client_id.as_bytes()),
    ]);
    if matches!(request.object.content, PostContent::Cover { .. }) {
        parts.push(p::uint(8, 1));
    }
    parts.push(p::uint(9, 0));
    match &request.visibility {
        PostVisibility::Everyone | PostVisibility::OnlyMe => {}
        PostVisibility::HiddenFrom { users, tags } => {
            ensure!(
                !users.is_empty() || tags.iter().any(|tag| *tag != 0),
                "Moments post hidden-from list empty"
            );
            parts.extend(user_list(14, 13, identities(users, "hidden-from")?));
            parts.extend(tag_list(37, 36, tags)?);
        }
        PostVisibility::VisibleTo { users, tags } => {
            ensure!(
                !users.is_empty() || tags.iter().any(|tag| *tag != 0),
                "Moments post visible-to list empty"
            );
            parts.extend(user_list(17, 16, identities(users, "visible-to")?));
            parts.extend(tag_list(39, 38, tags)?);
        }
    }
    p::message(&parts)
}

/// Decode a post reply (`SnsPostResponse`): field 2, the post as the server
/// stored it, with its ID. As the official client, only the `BaseResponse`
/// code is checked; `SpamTips` (field 3) is not read. A nonzero code is a
/// [`ServiceRejected`](crate::ServiceRejected) error. A reply that cannot be
/// decoded, or code 0 without a post that has an ID, is raised with the code
/// `moments_reply_invalid`: the post may still have been created.
pub fn decode_post(raw: &[u8]) -> Result<SnsObject> {
    let m = Message::decode(raw, "SnsPostResponse").context(REPLY_INVALID)?;
    let code = super::pages::base_code(&m).context(REPLY_INVALID)?;
    crate::ServiceRejected::check(crate::Service::Moments, code)?;
    let post = || -> Result<SnsObject> {
        let object = m
            .bytes(2)
            .filter(|raw| !raw.is_empty())
            .context("SnsPostResponse field 2: missing SnsObject")?;
        let object = SnsObject::decode_at(object, format!("{}.SnsObject", m.path()))?;
        ensure!(
            object.id != 0,
            "SnsPostResponse field 2: SnsObject without an ID"
        );
        Ok(object)
    };
    post().context(REPLY_INVALID)
}
