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
    /// What the post shares, for a post that shares something: a link, an
    /// article, a Channels post or live stream, a song, a Ting item, a Mini
    /// Program, a LiteApp or a note.
    pub share: Option<MomentShare>,
    /// Where the post was made, when it names a place or city.
    pub location: Option<MomentLocation>,
    /// Likes, oldest first.
    pub likes: Vec<MomentLike>,
    /// Comments, oldest first; deleted comments are left out.
    pub comments: Vec<MomentComment>,
    /// Whether this account likes the post, read from the like list.
    pub liked_by_me: bool,
    /// Whether the author pinned the post to the top of their album, as WeChat
    /// last said: with the post for one of this account's own, or with its
    /// author's album or pinned posts for anyone else's.
    pub pinned: bool,
    /// Whether the post is known to be deleted: this account deleted it, or
    /// WeChat says it was deleted. Only a read by ID returns such a post;
    /// lists leave it out and its media are not served.
    pub deleted: bool,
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
    /// A shared song.
    Music,
    /// A shared Ting audio item.
    TingListen,
    /// A shared Ting category or playlist.
    TingCategory,
    /// A shared Channels live stream.
    ChannelsLive,
    /// A shared Mini Program card.
    MiniProgram,
    /// A shared LiteApp card.
    LiteApp,
    /// A shared note from Favorites.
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
    /// Whether the full photo or video is offered. False for a share card's
    /// media, which the official client shows only as its thumbnail: ask for
    /// the thumbnail, as the full file answers `moment_media_full_not_offered`.
    /// A share card with no thumbnail address falls back to its full
    /// address, which the image server may refuse.
    pub full: bool,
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

/// What a post shares: a link, an article, a Channels post or another card.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentShare {
    /// What is shared.
    pub kind: MomentShareKind,
    /// Title, or the Channels post's or live stream's text.
    pub title: String,
    /// The account or Channels author it comes from, when given.
    pub source: Option<String>,
    /// The page address, http or https; article addresses keep only their
    /// public parameters. Absent for Channels posts and live streams, Ting
    /// items and notes, which open in WeChat rather than at an address.
    pub url: Option<String>,
    /// A second line: a song's singer, or the shared item's description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subtitle: Option<String>,
    /// A song's album.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub album: Option<String>,
    /// A song's audio address, http or https.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio_url: Option<String>,
    /// A song's low-bandwidth audio address, http or https.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub low_audio_url: Option<String>,
    /// A cover image address given by the card itself, http or https. Photos
    /// stored with the post are served by the media route instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cover_url: Option<String>,
    /// The app: a song's app ID, a Mini Program's user name or a LiteApp's ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_id: Option<String>,
    /// The shared item's ID: a Ting item or category ID, or a Channels live
    /// stream ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<String>,
    /// Live-stream status carried on a Channels live share card, when stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub live_status: Option<crate::message_summary::ChannelsLiveStatus>,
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
    /// A song.
    Music,
    /// A Ting audio item.
    TingListen,
    /// A Ting category or playlist.
    TingCategory,
    /// A Channels live stream.
    ChannelsLive,
    /// A Mini Program card.
    MiniProgram,
    /// A LiteApp card.
    LiteApp,
    /// A note from Favorites.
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
    /// WGS-84 latitude in degrees, when given.
    pub latitude: Option<f64>,
    /// WGS-84 longitude in degrees, when given.
    pub longitude: Option<f64>,
    /// Latitude as the post has it: for most places in mainland China it is GCJ-02.
    /// Put back in order when the post has latitude and longitude exchanged and its latitude is impossible.
    pub wechat_latitude: Option<f64>,
    /// Longitude as the post has it, in the same system as `wechatLatitude`.
    pub wechat_longitude: Option<f64>,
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
    /// Set on `search` responses: `true` when the scan exhausted stored posts or
    /// filled the page with an exact `next` cursor, `false` when it hit the per-page
    /// row scan budget so `next` continues scanning older stored posts. Omitted on
    /// unfiltered listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scan_complete: Option<bool>,
    /// Set on `search` responses: count of stored listed posts in `sns.db`
    /// within the requested scope (posts listed in `SnsMainTimeLineBreakFlag`
    /// or `SnsUserTimeLineBreakFlagV2`, not posts fetched only by ID; includes
    /// any deleted post whose album row awaits refresh). Omitted on unfiltered
    /// listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub saved_count: Option<u64>,
    /// Set on `search` responses: `true` when local Moments storage may be
    /// incomplete — always `true` when `author` is omitted; with `author`,
    /// `true` when `sns.db` is missing, has break-flag gaps, or has not reached
    /// the end of that album. Omitted on unfiltered listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub partial: Option<bool>,
}

/// A like, comment, reply or mention on this account's posts or comments, as
/// the profile's interaction notices hold it.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentNotice {
    /// Notice ID: the row's own ID in the profile, written in decimal. It
    /// stays the same for the notice's life and is never reused.
    pub id: String,
    /// What happened.
    pub kind: MomentNoticeKind,
    /// The post's ID, an unsigned 64-bit number written in decimal.
    pub moment_id: String,
    /// Who did it.
    pub from: String,
    /// Their display name, when given.
    pub from_name: Option<String>,
    /// Comment text; empty for a like.
    pub text: String,
    /// The comment's ID, written in decimal, for a comment, reply or mention.
    pub comment_id: Option<String>,
    /// The comment a reply answers; null for anything but a reply.
    pub reply_to: Option<MomentNoticeReplyTo>,
    /// When, in Unix seconds.
    pub at: i64,
    /// Whether it is unread. Notices of a muted post arrive read.
    pub unread: bool,
    /// Whether it concerns this account: a mention, a reply to one of its
    /// comments, or one WeChat flags as concerning it.
    pub related_to_me: bool,
}

/// The comment a reply notice answers, as far as the notice names it.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentNoticeReplyTo {
    /// Its comment ID, written in decimal, or null when the notice does not
    /// name it.
    pub id: Option<String>,
    /// Its author, or null when the notice does not name them.
    pub user: Option<String>,
}

/// What a Moments notice says happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentNoticeKind {
    /// A like.
    Like,
    /// A comment.
    Comment,
    /// A reply to a comment.
    Reply,
    /// This account was mentioned or tagged.
    Mention,
    /// A kind the profile stores that this build does not name.
    Other,
}

/// A page of Moments notices, newest first.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentNoticePage {
    /// Notices, newest first.
    pub items: Vec<MomentNotice>,
    /// The `before` value for the next page, or null at the end.
    pub next: Option<String>,
}

/// The `data` of a `moment_notice.removed` event: a deleted comment took this
/// notice off the notice list. It can name a notice no
/// `moment_notice.committed` announced, for example one stored before
/// notices were announced, or a comment and its deletion that arrived
/// together; ignore an ID you don't know.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentNoticeRemoved {
    /// The notice's ID, as `moment_notice.committed` and the notice list gave
    /// it.
    pub id: String,
    /// The post's ID, an unsigned 64-bit number written in decimal.
    pub moment_id: String,
    /// The deleted comment's ID, written in decimal, when the notice names it.
    pub comment_id: Option<String>,
}

/// Outcome of the cross-device `MomentsUnreadMsgStatus` notification after
/// marking local Moments notices read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentNoticeReadSyncState {
    /// No notification was needed because no notice with a positive creation
    /// time is stored in the profile.
    NotNeeded,
    /// WeChat accepted the `statusnotify` (opcode 7) notification.
    Accepted,
    /// WeChat rejected the `statusnotify` notification with a nonzero service
    /// code (see `serviceCode`).
    Rejected,
    /// Sending the `statusnotify` notification failed in transport or the
    /// upstream could not be reached. The local profile update still
    /// succeeded; repeating the request will try notifying again.
    Failed,
}

/// Result of marking stored Moments notices read (`POST /v1/accounts/{a}/moment-notices/read`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentNoticesRead {
    /// How many stored unread notices were marked read in the profile.
    #[ts(type = "number")]
    pub updated: usize,
    /// Highest notice creation time in the profile, in Unix seconds, or null
    /// when no notice with a positive timestamp is stored.
    pub up_to: Option<u32>,
    /// Whether other devices were notified via `MomentsUnreadMsgStatus`.
    pub remote_sync: MomentNoticeReadSyncState,
    /// WeChat's `BaseResponse` status code when the notification received a
    /// service reply, or null otherwise.
    pub service_code: Option<i32>,
}

/// The Moments feed's latest observed friend-post indicator from `SnsTopItem_1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentFeedIndicator {
    /// Whether the latest observed friend post has not been marked read yet.
    pub has_unread: bool,
    /// Latest friend post ID observed in Moments sync, an unsigned 64-bit
    /// number written in decimal. Multiple posts between syncs coalesce to this
    /// latest ID.
    pub latest_moment_id: String,
    /// Author's WeChat ID.
    pub author: String,
    /// Creation time of that latest post in Unix seconds.
    pub created_at: i64,
    /// Read-through cutoff in Unix seconds, or null when never marked read.
    pub last_read_at: Option<i64>,
}

/// Local Moments feed and notice status read from `sns/sns.db` without
/// querying WeChat (`GET /v1/accounts/{a}/moments/status`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentsStatus {
    /// Latest friend-post feed indicator from `SnsTopItem_1`, or null when
    /// none has been observed yet.
    pub feed: Option<MomentFeedIndicator>,
    /// Number of unread interaction notices in `SnsMessage_tmp3`.
    #[ts(type = "number")]
    pub unread_notice_count: usize,
}

/// Maximum valid Unix-second read-through cutoff for Moments feed reads,
/// matching the official client's `MomentsTimelineStatus` upper bound.
pub const MAX_MOMENT_FEED_READ_UP_TO: u32 = 0x7fff_fffe;

/// Outcome of cross-device notification after marking the Moments feed
/// indicator read (`POST /v1/accounts/{a}/moments/read`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentFeedReadSyncState {
    /// No notification was needed because no feed indicator is stored.
    NotNeeded,
    /// Outbound cross-device `MomentsTimelineStatus` notification is not sent
    /// by this build; the local profile was updated.
    NotSupported,
}

/// Result of marking the stored Moments feed indicator read
/// (`POST /v1/accounts/{a}/moments/read`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentFeedRead {
    /// Whether the stored feed indicator changed from unread to read.
    pub cleared: bool,
    /// Stored read-through cutoff in Unix seconds, or null when no feed
    /// indicator is stored.
    pub up_to: Option<u32>,
    /// Whether other devices were notified.
    pub remote_sync: MomentFeedReadSyncState,
}

/// The `result` of a `moment_comment` operation.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentCommentResult {
    /// The post's ID, written in decimal.
    pub moment_id: String,
    /// The ID of the comment this one replies to, when it is a reply.
    pub reply_to: Option<String>,
    /// The new comment's ID, written in decimal, once WeChat accepted it and
    /// its reply named it.
    pub comment_id: Option<String>,
    /// The new comment as the profile stores it, only in the response to a
    /// `POST .../comments` made after the comment succeeded (a repeat with
    /// the same key). The operation read under `/account-operations` carries
    /// only `commentId`; read the post with `GET .../moments/{id}` for the
    /// comment itself.
    pub comment: Option<MomentComment>,
    /// Whether WeChat has the comment.
    pub remote_outcome: MomentCommentOutcome,
    /// The error code when the comment failed or needs review.
    pub code: Option<String>,
}

/// Whether WeChat has a comment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentCommentOutcome {
    /// It was not sent.
    NotAttempted,
    /// It was sent and the outcome is not known; it is never sent again.
    Unknown,
    /// WeChat accepted it.
    Accepted,
    /// WeChat refused it.
    Rejected,
}
