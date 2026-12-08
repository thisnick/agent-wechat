//! The Moments payloads the API returns.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A Moments post.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Moment {
    /// Post ID, an unsigned 64-bit number written in decimal.
    pub id: String,
    /// Author's WeChat ID.
    pub author: String,
    /// Author's display name as stored with the post, when known.
    pub author_name: Option<String>,
    /// Creation time in Unix seconds.
    pub created_at: i64,
    /// Post text; empty when the post has none.
    pub text: String,
    /// What the post holds.
    pub kind: MomentKind,
    /// Photos or the video, in post order. Their content is at
    /// `/moments/{id}/media/{index}/content`.
    pub media: Vec<MomentMediaItem>,
    /// The shared link, article or Channels post, for a post that shares one.
    pub share: Option<MomentShare>,
    /// Where the post was made, when it names a place or city.
    pub location: Option<MomentLocation>,
    /// Likes, oldest first.
    pub likes: Vec<MomentLike>,
    /// Comments, oldest first; deleted comments are left out.
    pub comments: Vec<MomentComment>,
    /// Whether this account likes the post, read from the like list.
    pub liked_by_me: bool,
}

/// What a Moments post holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentKind {
    /// Text only.
    Text,
    /// One to nine photos.
    Images,
    /// One video.
    Video,
    /// A shared web page.
    Link,
    /// A shared Official Account article.
    Article,
    /// A shared Channels post.
    Channels,
    /// Another kind of post; its text, media and share card are shown when present.
    Other,
}

/// One photo or video of a post.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentMediaItem {
    /// Position in the post, used in the content route.
    pub index: u32,
    /// Photo or video.
    pub kind: MomentMediaKind,
    /// Width in pixels, when advertised.
    pub width: Option<u32>,
    /// Height in pixels, when advertised.
    pub height: Option<u32>,
    /// Video length in seconds, when advertised.
    pub duration_seconds: Option<f64>,
}

/// Whether a post's media item is a photo or a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentMediaKind {
    /// A photo.
    Image,
    /// A video.
    Video,
}

/// A shared link, article or Channels post.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentShare {
    /// What is shared.
    pub kind: MomentShareKind,
    /// Title, or the Channels post's text.
    pub title: String,
    /// The account or Channels author it comes from, when given.
    pub source: Option<String>,
    /// The page address; article addresses keep only their public parameters.
    /// Absent for Channels posts.
    pub url: Option<String>,
}

/// What a post shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentShareKind {
    /// A web page.
    Link,
    /// An Official Account article.
    Article,
    /// A Channels post.
    Channels,
}

/// Where a post was made.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentLocation {
    /// Place name.
    pub name: Option<String>,
    /// Place address.
    pub address: Option<String>,
    /// City.
    pub city: Option<String>,
    /// Latitude, when given.
    pub latitude: Option<f64>,
    /// Longitude, when given.
    pub longitude: Option<f64>,
}

/// A like.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentLike {
    /// Who liked the post.
    pub user: String,
    /// Their display name, when given.
    pub name: Option<String>,
    /// When, in Unix seconds.
    pub at: i64,
}

/// A comment.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentComment {
    /// Comment ID, written in decimal.
    pub id: String,
    /// Who commented.
    pub user: String,
    /// Their display name, when given.
    pub name: Option<String>,
    /// Comment text.
    pub text: String,
    /// The comment this one replies to.
    pub reply_to: Option<MomentReplyTo>,
    /// When, in Unix seconds.
    pub at: i64,
    /// Number of photos in the comment.
    pub image_count: u32,
    /// Stickers in the comment.
    pub stickers: Vec<MomentSticker>,
}

/// The comment a reply answers.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentReplyTo {
    /// Its comment ID, written in decimal.
    pub id: String,
    /// Its author.
    pub user: String,
}

/// A sticker in a comment.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentSticker {
    /// Sticker MD5.
    pub md5: String,
    /// Width, when given.
    pub width: Option<u32>,
    /// Height, when given.
    pub height: Option<u32>,
}

/// A page of the feed or an album, newest first.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentPage {
    /// Posts, newest first.
    pub items: Vec<Moment>,
    /// The `before` value for the next page, or null at the end.
    pub next: Option<String>,
    /// The server's footer text for an album that ends on this page, such as
    /// a limit on what the author shows; null otherwise.
    pub notice: Option<String>,
}

/// Request to publish a Moments post (links, articles, Channels, music, and
/// other official content styles).
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MomentPostRequest {
    /// Post caption text (`contentDesc`).
    pub caption: Option<String>,
    /// Content card to publish.
    pub content: MomentPostContent,
    /// Optional location attached to the post.
    pub location: Option<MomentPostLocation>,
    /// Post visibility; defaults to public.
    pub visibility: Option<MomentPostVisibility>,
    /// Friend WeChat IDs to mention (`WithUserList`).
    pub mentions: Option<Vec<String>>,
    /// Client deduplication ID; generated automatically when omitted.
    pub client_id: Option<String>,
}

/// Who can see a published Moments post.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum MomentPostVisibility {
    /// Visible to all friends.
    Public,
    /// Visible only to the author.
    Private,
    /// Visible only to the listed users and contact tag IDs.
    Include {
        /// Allowed friend WeChat IDs.
        #[serde(default)]
        users: Vec<String>,
        /// Allowed contact tag IDs.
        #[serde(default, rename = "tagIds")]
        tag_ids: Vec<u32>,
    },
    /// Hidden from the listed users and contact tag IDs.
    Exclude {
        /// Blocked friend WeChat IDs.
        #[serde(default)]
        users: Vec<String>,
        /// Blocked contact tag IDs.
        #[serde(default, rename = "tagIds")]
        tag_ids: Vec<u32>,
    },
}

/// Location attached to a published Moments post.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MomentPostLocation {
    /// City name.
    pub city: Option<String>,
    /// Place name (`poiName`).
    pub name: Option<String>,
    /// Place address (`poiAddress`).
    pub address: Option<String>,
    /// Latitude.
    pub latitude: Option<f64>,
    /// Longitude.
    pub longitude: Option<f64>,
    /// Country name.
    pub country: Option<String>,
}

/// Content card to publish to Moments.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum MomentPostContent {
    /// Shared web page (`contentStyle = 3`).
    Link {
        /// Link title.
        title: String,
        /// Optional description.
        description: Option<String>,
        /// Target HTTP/HTTPS URL.
        url: String,
        /// Optional thumbnail URL.
        #[serde(rename = "thumbUrl")]
        thumb_url: Option<String>,
        /// Optional source account display name.
        #[serde(rename = "sourceName")]
        source_name: Option<String>,
    },
    /// Shared Official Account article (`contentStyle = 3` with `<mmreadershare>`).
    Article {
        /// Article title.
        title: String,
        /// Optional digest or summary.
        digest: Option<String>,
        /// Article URL.
        url: String,
        /// Optional cover image URL.
        #[serde(rename = "coverUrl")]
        cover_url: Option<String>,
        /// Optional Official Account username (`gh_...` or `wxid_...`).
        #[serde(rename = "sourceUsername")]
        source_username: Option<String>,
        /// Optional Official Account display name.
        #[serde(rename = "sourceName")]
        source_name: Option<String>,
    },
    /// External video link (`contentStyle = 5`).
    VideoLink {
        /// Video title.
        title: String,
        /// Optional description.
        description: Option<String>,
        /// Target HTTP/HTTPS URL.
        url: String,
        /// Optional thumbnail URL.
        #[serde(rename = "thumbUrl")]
        thumb_url: Option<String>,
    },
    /// Shared Channels (视频号) video (`contentStyle = 28`).
    ChannelsVideo {
        /// Channels object ID (`objectId`).
        #[serde(rename = "objectId")]
        object_id: String,
        /// Channels object nonce ID (`objectNonceId`).
        #[serde(rename = "objectNonceId")]
        object_nonce_id: String,
        /// Channels author nickname.
        nickname: Option<String>,
        /// Channels author username.
        username: Option<String>,
        /// Channels author avatar URL.
        avatar: Option<String>,
        /// Channels post description.
        desc: Option<String>,
        /// Cover image URL.
        #[serde(rename = "coverUrl")]
        cover_url: Option<String>,
        /// Media URL.
        #[serde(rename = "mediaUrl")]
        media_url: Option<String>,
        /// Media width in pixels.
        width: Option<u32>,
        /// Media height in pixels.
        height: Option<u32>,
        /// Video duration in seconds.
        duration: Option<u32>,
    },
    /// Shared Channels long video (`contentStyle = 36`).
    ChannelsMegaVideo {
        /// Mega-video object ID (`objectId`).
        #[serde(rename = "objectId")]
        object_id: String,
        /// Mega-video object nonce ID (`objectNonceId`).
        #[serde(rename = "objectNonceId")]
        object_nonce_id: String,
        /// Author nickname.
        nickname: Option<String>,
        /// Author username.
        username: Option<String>,
        /// Author avatar URL.
        avatar: Option<String>,
        /// Description.
        desc: Option<String>,
        /// Cover image URL.
        #[serde(rename = "coverUrl")]
        cover_url: Option<String>,
        /// Media URL.
        #[serde(rename = "mediaUrl")]
        media_url: Option<String>,
    },
    /// Shared Channels live stream (`contentStyle = 34`).
    ChannelsLive {
        /// Live ID (`finderLiveID`).
        #[serde(rename = "liveId")]
        live_id: String,
        /// Channels object ID (`finderObjectID`).
        #[serde(rename = "objectId")]
        object_id: String,
        /// Channels object nonce ID (`finderNonceID`).
        #[serde(rename = "nonceId")]
        nonce_id: String,
        /// Channels host username (`finderUsername`).
        #[serde(rename = "finderUsername")]
        finder_username: String,
        /// Host nickname.
        nickname: Option<String>,
        /// Host avatar URL.
        #[serde(rename = "headUrl")]
        head_url: Option<String>,
        /// Live description.
        desc: Option<String>,
        /// Cover image URL.
        #[serde(rename = "coverUrl")]
        cover_url: Option<String>,
        /// Emit `<finderLiveInvite>` instead of `<finderLive>` when true.
        #[serde(default, rename = "asInvite")]
        as_invite: bool,
    },
    /// Classic music card (`contentStyle = 4`, `<musicInfo>`).
    Music {
        /// Song title.
        title: String,
        /// Singer or artist name.
        singer: Option<String>,
        /// Web page URL.
        #[serde(rename = "webUrl")]
        web_url: Option<String>,
        /// Audio stream URL.
        #[serde(rename = "dataUrl")]
        data_url: Option<String>,
        /// Low-bandwidth audio stream URL.
        #[serde(rename = "lowBandUrl")]
        low_band_url: Option<String>,
        /// Cover image URL.
        #[serde(rename = "coverUrl")]
        cover_url: Option<String>,
        /// Source app ID.
        #[serde(rename = "appId")]
        app_id: Option<String>,
    },
    /// Music share card (`contentStyle = 42`, `<musicShareItem>`).
    MusicShare {
        /// Song title.
        title: String,
        /// Singer name.
        singer: Option<String>,
        /// Album name.
        album: Option<String>,
        /// Web page URL.
        #[serde(rename = "webUrl")]
        web_url: Option<String>,
        /// Audio stream URL.
        #[serde(rename = "dataUrl")]
        data_url: Option<String>,
        /// Cover image URL.
        #[serde(rename = "coverUrl")]
        cover_url: Option<String>,
        /// Music ID (`mid`).
        mid: Option<String>,
        /// MV Channels object ID (`mvObjectId`).
        #[serde(rename = "mvObjectId")]
        mv_object_id: Option<String>,
        /// MV Channels nonce ID (`mvNonceId`).
        #[serde(rename = "mvNonceId")]
        mv_nonce_id: Option<String>,
        /// Song duration (`musicDuration`).
        duration: Option<u32>,
        /// App ID for source display (`appIdForSourceDisplay`).
        #[serde(rename = "appId")]
        app_id: Option<String>,
    },
    /// Ting audio card (`contentStyle = 47`, `<tingListenItem>`).
    TingListen {
        /// Listen ID (`listenId`).
        #[serde(rename = "listenId")]
        listen_id: String,
        /// Serialized `listenItem` payload.
        #[serde(rename = "listenItem")]
        listen_item: Option<String>,
        /// Ting item type (`type`).
        #[serde(rename = "itemType")]
        item_type: Option<u32>,
        /// Optional display title.
        title: Option<String>,
        /// Optional web URL.
        url: Option<String>,
    },
    /// Ting category or playlist card (`contentStyle = 48`, `<tingCategoryItem>`).
    TingCategory {
        /// Category ID (`categoryId`).
        #[serde(rename = "categoryId")]
        category_id: String,
        /// Serialized `categoryItem` payload.
        #[serde(rename = "categoryItem")]
        category_item: Option<String>,
        /// Ting category type (`type`).
        #[serde(rename = "itemType")]
        item_type: Option<u32>,
        /// Optional display title.
        title: Option<String>,
        /// Optional web URL.
        url: Option<String>,
    },
    /// WeChat note card (`contentStyle = 26`, `<noteinfo>`).
    Note {
        /// Note title.
        title: String,
        /// Note description.
        description: Option<String>,
        /// Note author.
        author: Option<String>,
        /// Validated `<dataitem>` XML elements.
        #[serde(rename = "dataItemsXml")]
        data_items_xml: Option<String>,
        /// Item count in `<datalist>`.
        #[serde(rename = "itemCount")]
        item_count: Option<u64>,
    },
    /// Mini Program card (`contentStyle = 30`, `<weappInfo>`).
    MiniProgram {
        /// Card title.
        title: String,
        /// Card description.
        description: Option<String>,
        /// Fallback web URL.
        url: Option<String>,
        /// Mini Program username (`gh_...@app`).
        #[serde(rename = "appUsername")]
        app_username: String,
        /// Target page path.
        #[serde(rename = "pagePath")]
        page_path: Option<String>,
        /// Mini Program version.
        version: Option<u32>,
        /// Thumbnail URL.
        #[serde(rename = "thumbUrl")]
        thumb_url: Option<String>,
    },
    /// LiteApp card (`contentStyle = 41`, `<liteApp>`).
    LiteApp {
        /// Card title.
        title: String,
        /// Card description.
        description: Option<String>,
        /// Fallback web URL.
        url: Option<String>,
        /// LiteApp ID.
        #[serde(rename = "appId")]
        app_id: String,
        /// Target path.
        path: Option<String>,
        /// Query string.
        query: Option<String>,
        /// Thumbnail URL.
        #[serde(rename = "thumbUrl")]
        thumb_url: Option<String>,
    },
    /// Chatbot history card (`contentStyle = 60`, `<chatbothistory>`).
    ChatbotHistory {
        /// Card title.
        title: String,
        /// Card summary.
        summary: Option<String>,
        /// File ID.
        #[serde(rename = "fileId")]
        file_id: String,
        /// AES key.
        #[serde(rename = "aesKey")]
        aes_key: Option<String>,
        /// File MD5.
        md5: Option<String>,
    },
}
