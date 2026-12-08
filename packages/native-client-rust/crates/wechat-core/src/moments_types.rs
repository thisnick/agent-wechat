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

/// Body for posting a comment or reply on a Moments post.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MomentCommentInput {
    /// Plain text content of the comment (1 to 2000 UTF-8 bytes).
    pub content: String,
    /// Optional comment ID to reply to on the same post.
    #[ts(optional)]
    pub reply_to_comment_id: Option<i32>,
}

/// Body for requesting one Moments sync batch.
#[derive(Clone, Debug, Default, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MomentSyncInput {
    /// Base64-encoded Moments sync key from a previous batch, or omitted for initial sync.
    #[ts(optional)]
    pub cursor: Option<String>,
}

/// One notification event decoded from a Moments sync batch (command 46).
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentSyncEvent {
    /// Target post ID in decimal.
    pub post_id: String,
    /// Acting WeChat ID.
    pub from_user: String,
    /// Acting user display name.
    pub from_name: String,
    /// Target WeChat ID.
    pub to_user: String,
    /// Target user display name.
    pub to_name: String,
    /// Action kind: `1` like, `2` comment, `5` mention (or server-specific value).
    pub kind: u32,
    /// Comment text when `kind` is a comment.
    pub content: String,
    /// Server-assigned comment ID, when present.
    pub comment_id: Option<i32>,
    /// Parent comment ID when replying to an existing comment.
    pub reply_comment_id: Option<i32>,
    /// Unix timestamp in seconds when supplied by the server.
    pub created_at: Option<u32>,
}

/// Result of one Moments sync batch (`mmsnssync`).
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentSyncPage {
    /// Merged base64-encoded sync cursor to pass on the next sync request.
    pub cursor: String,
    /// Continuation flags returned by the server, if any.
    pub continuation_flags: Option<u32>,
    /// Interaction events received in this batch (command 46).
    pub events: Vec<MomentSyncEvent>,
    /// Decimal IDs of posts updated in the local profile from this batch (command 45).
    pub updated_post_ids: Vec<String>,
    /// Command IDs carried in the batch that this build left unapplied.
    pub unknown_command_ids: Vec<i32>,
}
