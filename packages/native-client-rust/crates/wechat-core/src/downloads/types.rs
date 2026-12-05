//! Typed contracts and errors for multi-select message downloads.
use serde::{Deserialize, Serialize};
use std::fmt;

/// Maximum number of unique messages accepted in one download preview or bundle request.
pub const MAX_DOWNLOAD_MESSAGES: usize = 100;
/// Maximum byte length accepted for a single opaque message ID.
pub const MAX_DOWNLOAD_MESSAGE_ID_BYTES: usize = 8192;

/// Requested quality policy for a multi-message download.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DownloadQuality {
    /// Prefer original files when offered, automatically falling back to the best available copy.
    #[default]
    Original,
    /// Prefer compressed standard/normal copies without fetching uncached originals.
    Standard,
}

/// Output packaging of a download bundle's `/content` stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DownloadPackaging {
    /// One selected downloadable item saved directly with its real filename and media type.
    SingleFile,
    /// Multiple items packaged into a streaming ZIP archive with `manifest.json` (and `messages.txt` when text is included).
    Zip,
}

/// Lifecycle state of an ephemeral download bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DownloadBundleState {
    /// Missing attachments are still being retrieved from WeChat.
    Preparing,
    /// All downloadable items have settled and `/content` can be streamed.
    Ready,
    /// No selected items could be downloaded or preparation failed.
    Failed,
    /// Cancelled before completion.
    Cancelled,
}

/// Logical kind of one message included in a download bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DownloadItemKind {
    /// Text message, quote reply, link card, location, contact card, or structured notice rendered to text.
    Text,
    /// Image attachment.
    Image,
    /// Video attachment or Channels video.
    Video,
    /// File attachment.
    File,
    /// Playable voice note.
    Voice,
    /// Sticker attachment.
    Sticker,
}

/// Variant selected for one message inside a download plan or bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DownloadVariant {
    /// Rendered UTF-8 text content.
    Text,
    /// Full-resolution original media or unchanged file attachment.
    Original,
    /// Standard compressed image copy.
    Standard,
    /// Normal playback video or decoded WAV voice note.
    Normal,
    /// Cached thumbnail fallback.
    Thumbnail,
    /// Raw encoded voice bytes.
    Encoded,
}

/// Lifecycle state of one message inside a download preview or bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DownloadItemState {
    /// Ready locally (already cached media or rendered text).
    Ready,
    /// Preview-only state indicating the file will be retrieved from WeChat when started.
    NeedsFetch,
    /// Waiting for a media transfer slot.
    Queued,
    /// Actively transferring from WeChat.
    Downloading,
    /// Requested variant was unavailable or failed; resolved using an available fallback copy.
    FallbackReady,
    /// Expired, unsupported, or uncached under `cachedOnly` with no usable fallback.
    Skipped,
    /// Retrieval failed with no usable fallback.
    Failed,
    /// Cancelled before finishing.
    Cancelled,
}

/// Machine-readable reason explaining why a download item fell back from its requested variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DownloadFallbackReason {
    /// The message did not offer an original copy.
    OriginalNotOffered,
    /// The original copy is expired on WeChat.
    OriginalExpired,
    /// Retrieving the original copy failed, so an available copy was used instead.
    OriginalFailed,
    /// `cachedOnly` prevented fetching the uncached original copy.
    OriginalNotCached,
    /// The standard copy was unavailable, so a cached thumbnail was used.
    StandardUnavailable,
}

impl DownloadFallbackReason {
    /// Stable snake_case identifier matching the serialized API enum.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OriginalNotOffered => "original_not_offered",
            Self::OriginalExpired => "original_expired",
            Self::OriginalFailed => "original_failed",
            Self::OriginalNotCached => "original_not_cached",
            Self::StandardUnavailable => "standard_unavailable",
        }
    }
}

/// Machine-readable reason explaining why a download item was skipped or failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DownloadItemReason {
    /// Media is expired on WeChat.
    MediaExpired,
    /// `cachedOnly` prevented fetching uncached media.
    MediaNotCached,
    /// Account is disconnected or network transfers are suspended.
    MediaDisconnected,
    /// Media attachment kind or encoding is not supported for download.
    UnsupportedMedia,
    /// Media bytes or metadata are currently unavailable.
    MediaUnavailable,
    /// Starting or completing the media transfer failed.
    MediaTransferFailed,
    /// Cached bytes failed integrity verification or could not be opened.
    MediaIntegrityFailed,
    /// Media transfer was cancelled before finishing.
    MediaCancelled,
}

impl DownloadItemReason {
    /// Stable snake_case identifier matching the serialized API enum.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MediaExpired => "media_expired",
            Self::MediaNotCached => "media_not_cached",
            Self::MediaDisconnected => "media_disconnected",
            Self::UnsupportedMedia => "unsupported_media",
            Self::MediaUnavailable => "media_unavailable",
            Self::MediaTransferFailed => "media_transfer_failed",
            Self::MediaIntegrityFailed => "media_integrity_failed",
            Self::MediaCancelled => "media_cancelled",
        }
    }

    /// Maps an asset or transfer job's state and optional machine reason to a typed item reason.
    pub(crate) fn from_media_state_and_reason(state: &str, reason: Option<&str>) -> Self {
        match reason {
            Some("media_expired") => Self::MediaExpired,
            Some("media_not_cached") => Self::MediaNotCached,
            Some("media_disconnected") => Self::MediaDisconnected,
            Some("unsupported_media" | "unsupported_media_variant") => Self::UnsupportedMedia,
            Some("media_integrity_failed") => Self::MediaIntegrityFailed,
            Some("media_cancelled") => Self::MediaCancelled,
            Some("media_transfer_failed" | "media_transfer_start_failed") => {
                Self::MediaTransferFailed
            }
            _ => match state {
                "expired" => Self::MediaExpired,
                "unsupported" => Self::UnsupportedMedia,
                "cancelled" => Self::MediaCancelled,
                "failed" => Self::MediaTransferFailed,
                _ => Self::MediaUnavailable,
            },
        }
    }
}

/// Machine-readable error code explaining why a download bundle ended in `failed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DownloadBundleReason {
    /// None of the selected messages had a downloadable copy.
    NoDownloadableItems,
    /// Finalizing or verifying the ready bundle failed.
    DownloadFinalizeFailed,
}

/// Request to preview or start downloading one or more stored messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageDownloadRequest {
    /// Ordered, unique opaque local message IDs to download (1..=100).
    pub message_ids: Vec<String>,
    /// Optional source chat ID guard. When provided, every referenced message must belong to this chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub source_thread_id: Option<String>,
    /// Preferred quality (`original` by default, with automatic fallback; or `standard`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub quality: Option<DownloadQuality>,
    /// When true, never start WeChat media transfers; use only rendered text and already-cached bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typescript", ts(optional))]
    pub cached_only: Option<bool>,
}

impl MessageDownloadRequest {
    /// Effective quality policy, defaulting to [`DownloadQuality::Original`].
    pub fn effective_quality(&self) -> DownloadQuality {
        self.quality.unwrap_or_default()
    }

    /// Effective cached-only flag, defaulting to `false`.
    pub fn is_cached_only(&self) -> bool {
        self.cached_only.unwrap_or(false)
    }
}

/// Resolved plan or live progress for one selected message in a download.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MessageDownloadItem {
    /// Opaque local message ID.
    pub message_id: String,
    /// Logical message kind.
    pub kind: DownloadItemKind,
    /// Entry path inside the ZIP archive (or raw filename for single-file downloads), or null when skipped/failed.
    pub archive_path: Option<String>,
    /// Variant requested under the chosen quality policy.
    pub requested_variant: DownloadVariant,
    /// Variant actually selected or used, or null when no downloadable copy exists.
    pub resolved_variant: Option<DownloadVariant>,
    /// Why a fallback variant was chosen, or null when the requested variant was used.
    pub fallback_reason: Option<DownloadFallbackReason>,
    /// Current state of this item.
    pub state: DownloadItemState,
    /// Known or advertised size in bytes, or null when the sender omitted size metadata.
    #[cfg_attr(feature = "typescript", ts(type = "number | null"))]
    pub estimated_bytes: Option<u64>,
    /// True when `estimatedBytes` is known; false when the size is unknown until retrieved.
    pub size_known: bool,
    /// Exact verified size in bytes once ready, or null until ready.
    #[cfg_attr(feature = "typescript", ts(type = "number | null"))]
    pub actual_bytes: Option<u64>,
    /// Bytes transferred so far for this item.
    #[cfg_attr(feature = "typescript", ts(type = "number"))]
    pub completed_bytes: u64,
    /// Media asset ID backing this item when it is a media attachment.
    pub asset_id: Option<String>,
    /// Active or finished media transfer job ID when a transfer was started.
    pub job_id: Option<String>,
    /// Machine-readable reason when skipped or failed, or null otherwise.
    pub reason: Option<DownloadItemReason>,
}

/// Aggregate item and size totals for a download preview or active bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MessageDownloadSummary {
    /// Total selected messages inspected.
    pub total_items: u32,
    /// Number of items that will be or were included in the download.
    pub included_items: u32,
    /// Number of items skipped because they are expired, unsupported, or uncached under `cachedOnly`.
    pub skipped_items: u32,
    /// Number of items that failed retrieval with no usable fallback.
    pub failed_items: u32,
    /// Number of items using a fallback variant instead of the requested variant.
    pub fallback_items: u32,
    /// Sum of bytes already cached locally (plus rendered text).
    #[cfg_attr(feature = "typescript", ts(type = "number"))]
    pub cached_bytes: u64,
    /// Sum of known advertised bytes that must be retrieved from WeChat.
    #[cfg_attr(feature = "typescript", ts(type = "number"))]
    pub fetch_bytes: u64,
    /// Number of included items whose size is unknown until retrieved.
    pub unknown_size_count: u32,
    /// Number of items that require a WeChat media transfer.
    pub fetch_count: u32,
}

/// Precomputed difference between `standard` and `original` quality for the same selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DownloadOriginalUpgrade {
    /// Number of selected items that offer a higher-quality original copy.
    pub upgradable_count: u32,
    /// Additional known bytes required by choosing `original` over `standard`.
    #[cfg_attr(feature = "typescript", ts(type = "number"))]
    pub additional_bytes: u64,
    /// Number of upgradable originals whose advertised size is unknown.
    pub unknown_size_count: u32,
}

/// Side-effect-free preview of what a multi-message download will produce.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MessageDownloadPreview {
    /// Suggested filename for the downloaded file or ZIP archive.
    pub suggested_filename: String,
    /// Whether this download will stream one raw file or a ZIP archive.
    pub packaging: DownloadPackaging,
    /// Effective quality policy used to build this preview.
    pub quality: DownloadQuality,
    /// Whether `messages.txt` will be included when `packaging` is `zip`.
    pub includes_text_file: bool,
    /// Aggregate counts and estimated byte totals.
    pub summary: MessageDownloadSummary,
    /// Precomputed upgrade delta for toggling original files on or off.
    pub original_upgrade: DownloadOriginalUpgrade,
    /// Ordered per-message preview items in chronological order.
    pub items: Vec<MessageDownloadItem>,
}

/// Ephemeral download bundle state and live transfer progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "typescript", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MessageDownload {
    /// Opaque ephemeral download bundle ID.
    pub id: String,
    /// ID of the account this download belongs to.
    pub account_id: String,
    /// Current bundle lifecycle state.
    pub state: DownloadBundleState,
    /// Output packaging (`single_file` or `zip`).
    pub packaging: DownloadPackaging,
    /// Requested quality policy.
    pub quality: DownloadQuality,
    /// Suggested filename for saving the downloaded response.
    pub suggested_filename: String,
    /// Exact byte length of `/content` once `state` is `ready`, or null beforehand.
    #[cfg_attr(feature = "typescript", ts(type = "number | null"))]
    pub content_bytes: Option<u64>,
    /// MIME type of `/content` once `state` is `ready`, or null beforehand.
    pub content_type: Option<String>,
    /// Aggregate bytes ready or transferred so far across all included items.
    #[cfg_attr(feature = "typescript", ts(type = "number"))]
    pub completed_bytes: u64,
    /// Aggregate known total bytes across included items, or null if any included item size is unknown.
    #[cfg_attr(feature = "typescript", ts(type = "number | null"))]
    pub total_bytes: Option<u64>,
    /// Aggregate item and byte summary.
    pub summary: MessageDownloadSummary,
    /// Ordered per-message progress and resolution records.
    pub items: Vec<MessageDownloadItem>,
    /// Machine-readable error code when `state` is `failed`, or null otherwise.
    pub reason: Option<DownloadBundleReason>,
    /// When the download bundle was created, as an RFC 3339 timestamp.
    pub created_at: String,
    /// When the download bundle last changed, as an RFC 3339 timestamp.
    pub updated_at: String,
    /// When this ephemeral bundle expires if unused, as an RFC 3339 timestamp.
    pub expires_at: String,
}

/// Streaming response body opened by `Core::open_message_download_content`.
pub struct MessageDownloadContent {
    pub content_type: String,
    pub filename: String,
    pub byte_length: u64,
    pub body: Box<dyn std::io::Read + Send>,
}

/// Typed errors returned by multi-select message download operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// Token lacks `media` scope for a selection containing media messages.
    MediaScopeRequired,
    /// Request validation failed (empty list, >100 items, duplicate IDs, or invalid ID).
    InvalidRequest,
    /// The referenced account does not exist.
    AccountNotFound,
    /// One or more requested message IDs were not found in the account profile.
    MessageNotFound,
    /// A message did not match the requested `sourceThreadId` guard.
    SourceThreadMismatch,
    /// A selected message was recalled and cannot be downloaded.
    MessageRecalled,
    /// A selected message is a system notice or unsupported non-downloadable row.
    UnsupportedMessage,
    /// Download bundle ID does not exist, expired, or was invalidated by logout.
    NotFound,
    /// `/content` was requested before the bundle reached `ready`.
    NotReady,
    /// Account is disconnected or network transfers are suspended when retrieval is needed.
    AccountDisconnected,
    /// Cached bytes failed integrity verification or could not be opened.
    IntegrityFailed,
    /// Underlying store or profile error.
    Internal(String),
}

impl DownloadError {
    /// Stable machine-readable error code exposed over HTTP.
    pub fn code(&self) -> &'static str {
        match self {
            Self::MediaScopeRequired => "forbidden",
            Self::InvalidRequest => "invalid_download_request",
            Self::AccountNotFound => "account_not_found",
            Self::MessageNotFound => "message_not_found",
            Self::SourceThreadMismatch => "download_source_thread_mismatch",
            Self::MessageRecalled => "message_recalled",
            Self::UnsupportedMessage => "unsupported_download_message_type",
            Self::NotFound => "download_not_found",
            Self::NotReady => "download_not_ready",
            Self::AccountDisconnected => "media_disconnected",
            Self::IntegrityFailed => "media_integrity_failed",
            Self::Internal(_) => "download_failed",
        }
    }
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Internal(detail) => write!(f, "{detail}"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for DownloadError {}
