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
    /// A shared song or music-video card.
    Music,
    /// A shared Ting listen item.
    TingListen,
    /// A shared Ting category or playlist.
    TingCategory,
    /// A shared Channels live stream or invite.
    ChannelsLive,
    /// A shared Channels mega video.
    ChannelsMegaVideo,
    /// A shared Mini Program card.
    MiniProgram,
    /// A shared LiteApp card.
    LiteApp,
    /// A shared WeChat Note card.
    Note,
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

/// A shared link, article, music, Ting, Channels, Mini Program, LiteApp, or Note card.
#[derive(Clone, Debug, Default, Serialize, Deserialize, TS, schemars::JsonSchema)]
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
    /// Optional subtitle, singer, or path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subtitle: Option<String>,
    /// Optional album name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub album: Option<String>,
    /// Optional audio or media stream URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio_url: Option<String>,
    /// Optional low-bandwidth audio URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub low_audio_url: Option<String>,
    /// Optional cover image URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_url: Option<String>,
    /// Optional source app ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_id: Option<String>,
    /// Optional song duration in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_ms: Option<u32>,
    /// Optional item identifier (song ID, Ting ID, or Channels live/object ID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<String>,
}

/// What a post shares.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MomentShareKind {
    /// A web page.
    #[default]
    Link,
    /// An Official Account article.
    Article,
    /// A Channels post.
    Channels,
    /// A music or music-video card.
    Music,
    /// A Ting listen item.
    TingListen,
    /// A Ting category or playlist.
    TingCategory,
    /// A Channels live stream or invite.
    ChannelsLive,
    /// A Channels mega video.
    ChannelsMegaVideo,
    /// A Mini Program card.
    MiniProgram,
    /// A LiteApp card.
    LiteApp,
    /// A WeChat Note card.
    Note,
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
