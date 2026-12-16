//! Contract for sending several images and videos as one batch.
use super::{ImageSendQuality, MediaKind, MediaSendRequest, VideoSendQuality};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Kind of the media job that sends a batch.
pub const SEND_BATCH_KIND: &str = "send_batch";

/// Discriminator for a batch of images and videos on the messages resource.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaBatchSendKind {
    /// Send several uploaded images and videos, one after another.
    MediaBatch,
}

/// Request to send 2 to 99 uploaded images and videos to one chat. They are sent one after
/// another in the order given, each as its own message. With `asSet`, WeChat shows them together
/// as one set. The response is a `send_batch` media job.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaBatchSendRequest {
    /// Must be `media_batch`.
    pub kind: MediaBatchSendKind,
    /// ID of the chat to send to.
    pub thread_id: String,
    /// Show the items together as one set, as WeChat's option to show photos merged after
    /// sending does. Needs at least 3 items. False when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub as_set: Option<bool>,
    /// Reply to an earlier saved message in the same chat. Only the first item carries the reply
    /// reference, as in the official client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quote: Option<crate::QuoteSendReference>,
    /// The images and videos to send, 2 to 99, in the order they are sent.
    pub items: Vec<MediaBatchItem>,
}
impl MediaBatchSendRequest {
    /// The request as a job plan seals it. `quote` is left out because this type rejects unknown
    /// fields, so a daemon without reply sending can still read the plan, whose `media_quote`
    /// carries the reply.
    pub(crate) fn sealed(self) -> Self {
        Self {
            quote: None,
            ..self
        }
    }
}

/// One image or video of a batch send. Its fields mean the same as in a single media send.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaBatchItem {
    /// `image` or `video`.
    pub kind: MediaKind,
    /// ID of the uploaded source to send, as returned by the upload route.
    pub source_id: String,
    /// ID of an uploaded JPEG to use as the standard-size copy of an image instead of generating
    /// one. Only valid for images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub standard_source_id: Option<String>,
    /// ID of an uploaded JPEG to use as the thumbnail instead of generating one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thumbnail_source_id: Option<String>,
    /// Length of a video in seconds, from 1 to 3600. Optional, because the daemon measures the
    /// video itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub play_seconds: Option<u32>,
    /// How to send a video, `normal` by default or `original`. Only valid for videos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub video_quality: Option<VideoSendQuality>,
    /// `original` includes a full-resolution original; `standard`, the default, offers only
    /// compressed standard and thumbnail copies. Only valid for images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image_quality: Option<ImageSendQuality>,
}

impl MediaBatchItem {
    /// The single send this item becomes.
    pub(crate) fn send_request(&self, thread_id: &str) -> MediaSendRequest {
        MediaSendRequest {
            thread_id: thread_id.to_owned(),
            kind: self.kind,
            source_id: self.source_id.clone(),
            standard_source_id: self.standard_source_id.clone(),
            thumbnail_source_id: self.thumbnail_source_id.clone(),
            play_seconds: self.play_seconds,
            duration_ms: None,
            video_quality: self.video_quality,
            image_quality: self.image_quality,
            quote: None,
        }
    }
}

/// The `result` of a `send_batch` media job.
#[derive(Clone, Debug, Default, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaBatchResult {
    /// IDs of the messages sent so far, in item order.
    pub message_ids: Vec<String>,
    /// The set the items are shown in, when the batch was sent with `asSet`. Null otherwise.
    pub media_group: Option<MediaBatchGroup>,
    /// What happened to each item, in request order.
    pub items: Vec<MediaBatchItemOutcome>,
}

/// The set a batch's items are shown in.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MediaBatchGroup {
    /// ID that every item of the set carries.
    pub id: String,
    /// Number of items in the set.
    pub count: u32,
}

/// What happened to one item of a batch send.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MediaBatchItemOutcome {
    /// Position of the item in the request, from 0.
    pub index: u32,
    /// `image` or `video`.
    pub kind: MediaKind,
    /// ID of the uploaded source the item sends.
    pub source_id: String,
    /// ID of the item's own `send` job. Null until the item is queued.
    pub job_id: Option<String>,
    /// Where the item stands.
    pub state: MediaBatchItemState,
    /// WeChat's ID of the sent message once WeChat accepted it. Null until then.
    pub server_message_id: Option<String>,
    /// ID of the sent message in the profile, once it is there. Null until then.
    pub message_id: Option<String>,
    /// Error code when the item failed, was cancelled or needs review. Null otherwise.
    pub reason: Option<String>,
    /// True when retrying the batch sends this item again.
    pub retryable: bool,
}

/// Where one item of a batch send stands.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, TS, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaBatchItemState {
    /// Not sent yet.
    Pending,
    /// Being sent.
    Sending,
    /// WeChat took the item.
    Accepted,
    /// The item was not sent. Retrying the batch sends it again.
    Failed,
    /// The item was cancelled before it was sent. Retrying the batch sends it again.
    Cancelled,
    /// WeChat may have the item, but the outcome is unknown. Check the chat before sending it
    /// again; retrying the batch never resends it.
    NeedsReview,
}
