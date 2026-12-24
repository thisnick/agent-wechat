//! Typed models for Ting (听一听) and BizListen (公众号听全文) payloads.

use serde::{Deserialize, Serialize};

/// One playable audio or music track item.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingTrackItem {
    /// Server `listenId`.
    pub listen_id: String,
    /// Display title of the track or article.
    pub title: String,
    /// Artist, speaker, or source account name.
    pub author: String,
    /// Cover artwork HTTP(S) URL.
    pub cover_url: Option<String>,
    /// Direct playable audio HTTP(S) URL, when embedded.
    pub audio_url: Option<String>,
    /// Original web or article URL, when present.
    pub web_url: Option<String>,
    /// Duration in milliseconds.
    pub duration_ms: u32,
    /// Parent category or playlist ID.
    pub category_id: Option<String>,
    /// `MMListenItem.type` numeric discriminator.
    pub item_type: u32,
    /// Whether the current account liked this track.
    pub is_liked: bool,
    /// Whether the track is currently playable.
    pub is_playable: bool,
    /// Optional source or recommendation label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_desc: Option<String>,
}

/// One Ting playlist, album, or radio category.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingCategoryItem {
    /// Server `categoryId`.
    pub category_id: String,
    /// Category or playlist name.
    pub name: String,
    /// Subtitle or creator label.
    pub sub_title: String,
    /// Cover HTTP(S) URL.
    pub cover_url: Option<String>,
    /// Number of items inside this category.
    pub item_count: u32,
    /// `MMListenCategoryItem.type`.
    pub category_type: u32,
    /// Whether the current account subscribed/liked this category.
    pub is_liked: bool,
}

/// Playback resolution result from `listenplay`, `listenaudiogetttsinfo`, or `listenaudiottsplay`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingPlayInfo {
    /// Target `listenId`.
    pub listen_id: String,
    /// Resolved audio stream HTTP(S) URL.
    pub play_url: Option<String>,
    /// Expiration Unix timestamp for `play_url`, if supplied.
    pub expire_time: u32,
    /// Whether only a trial preview is available.
    pub is_try: bool,
    /// Whether the track is currently limit-free.
    pub is_limit_free: bool,
    /// Whether copyright restricts playback.
    pub is_no_copyright: bool,
    /// Server explanation when unplayable.
    pub unplayable_msg: Option<String>,
    /// Server wording for trial playback.
    pub try_wording: Option<String>,
    /// Resolved duration in milliseconds.
    pub duration_ms: u32,
    /// Synthesized TTS text returned with audio chunks.
    pub tts_text: Option<String>,
}

/// One comment entry from `listencommentinfo`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingCommentEntry {
    /// Comment identifier.
    pub comment_id: String,
    /// Commenter nickname.
    pub nickname: String,
    /// Commenter avatar HTTP(S) URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_img: Option<String>,
    /// Comment body text.
    pub content: String,
    /// Like count on the comment.
    pub like_num: u32,
    /// Creation Unix timestamp in seconds.
    pub create_time: u32,
    /// Whether the current account liked this comment.
    pub is_liked: bool,
    /// Reply target nickname, if formatted as a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

/// User preference flags returned by `listengetuserconfig` and saved via `listenreplaceuserconfig`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingUserConfig {
    /// Enable personalized recommendations.
    #[serde(default)]
    pub is_personalized_recommend: bool,
    /// Auto-play related video items.
    #[serde(default)]
    pub is_auto_play_relate_video: bool,
    /// Show Ting entry in pull-down panel.
    #[serde(default)]
    pub is_show_in_dropdown: bool,
    /// Use high quality streams over mobile networks.
    #[serde(default)]
    pub use_sq_url_in_mobile_network: bool,
    /// Make shared radio visible to friends.
    #[serde(default)]
    pub is_shared_listen_radio_visible_to_friend: bool,
}

/// One incremental sync item from `listensync` or `listennewsync`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingSyncItem {
    /// Unique sync item ID.
    pub sync_id: String,
    /// Sync item type discriminator.
    #[serde(default)]
    pub item_type: u32,
    /// Display title.
    pub title: String,
    /// Subtitle.
    #[serde(default)]
    pub sub_title: String,
    /// Description text.
    #[serde(default)]
    pub desc: String,
    /// Associated `listenId`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_id: Option<String>,
    /// Associated `categoryId`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_id: Option<String>,
}

/// Decoded lyric payload from `listengetlyric`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingLyricReply {
    /// Original lyric text (LRC or plain text).
    pub lyric: Option<String>,
    /// Translated lyric text, when supplied.
    pub translate_lyric: Option<String>,
}

/// Decoded comment list payload from `listencommentinfo`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingCommentsReply {
    /// Parsed comment entries.
    pub comments: Vec<TingCommentEntry>,
    /// Total comment count reported by the server.
    pub comment_num: u32,
}

/// Decoded incremental sync payload from `listensync` / `listennewsync`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingSyncReply {
    /// Parsed sync items.
    pub items: Vec<TingSyncItem>,
    /// Base64-encoded continuation sync buffer.
    pub sync_buffer_base64: Option<String>,
}

/// Decoded BizListen article-to-audio metadata.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BizListenArticleReply {
    /// Resolved `listenId` for the article, if returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_id: Option<String>,
    /// Direct audio URL returned by `bizlistenaudioinit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_url: Option<String>,
    /// ASR paragraph summary returned by `bizlistengetasrparagraph`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// One card inside a Ting discovery, user-page, category, or search section.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingCardItem {
    /// Card identifier.
    pub card_id: String,
    /// Target `categoryId`, if this card opens a category or playlist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_id: Option<String>,
    /// Target `listenId`, if this card links directly to a track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_id: Option<String>,
    /// Display title.
    pub title: String,
    /// Subtitle or secondary label.
    pub sub_title: String,
    /// Cover HTTP(S) URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// Card type discriminator.
    pub card_type: u32,
    /// Number of items inside this card/category.
    pub item_count: u32,
    /// Whether the current account liked/subscribed to this card.
    pub is_liked: bool,
    /// Preview tracks embedded in the card, when provided.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preview_tracks: Vec<TingTrackItem>,
}

/// One titled section returned by Ting discovery, user-page, category, or search RPCs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingSectionItem {
    /// Section identifier.
    pub section_id: String,
    /// Section heading.
    pub title: String,
    /// Section subtitle.
    pub sub_title: String,
    /// Cards contained in this section.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<TingCardItem>,
    /// Tracks contained in this section.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<TingTrackItem>,
}

/// Decoded response from Ting discovery, user-page, category, feed, and search RPCs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TingFeedReply {
    /// Tracks collected across all lines or buckets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<TingTrackItem>,
    /// Categories / playlists collected across the response.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<TingCategoryItem>,
    /// Titled sections preserving server grouping.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<TingSectionItem>,
    /// Whether another page is available.
    #[serde(default)]
    pub has_more: bool,
    /// Base64-encoded continuation cursor for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_buffer_base64: Option<String>,
}
