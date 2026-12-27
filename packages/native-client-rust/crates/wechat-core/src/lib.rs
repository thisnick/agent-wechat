//! Account coordination, durable intents and profile application barriers.
mod account_lock;
mod account_network;
pub mod app_subtypes;
mod article_markdown;
mod article_media;
mod async_bridge;
mod business_contacts;
mod call_records;
pub mod call_types;

pub mod calls;
mod catalog_search;
mod channels_stream;
mod computer_name;
mod contact_cards;
mod contact_profile;
mod search_text;
mod video_stream;
pub use contact_cards::ContactCardSendRequest;
pub use contact_profile::{ContactRegion, ContactSource, ContactSourceKind};
mod contact_sort;
pub mod downloads;
pub use downloads::{
    DownloadBundleReason, DownloadBundleState, DownloadError, DownloadFallbackReason,
    DownloadItemKind, DownloadItemReason, DownloadItemState, DownloadOriginalUpgrade,
    DownloadPackaging, DownloadQuality, DownloadVariant, MessageDownload, MessageDownloadContent,
    MessageDownloadItem, MessageDownloadPreview, MessageDownloadRequest, MessageDownloadSummary,
};
mod due_reminders;
pub use due_reminders::DueMessageReminder;
mod chat_history;
#[cfg(test)]
mod deep_xml_tests;
#[cfg(test)]
mod due_reminders_tests;
pub use chat_history::{ChatHistory, ChatHistoryItem, ChatHistoryItemKind, ChatHistoryUnavailable};
mod event_payloads;
pub use event_payloads::*;
mod format;
mod forward_handle;
pub use forward_handle::ForwardAccount;
mod forwarded;
mod group_administration_types;
pub use group_administration_types::{GroupAdministrators, GroupJoinApproval};
mod group_administrators;
mod group_handle;
mod group_note_send;
pub use group_note_send::GroupNoteSendRequest;
mod group_notes;
mod group_pin_notices;
mod group_pin_summary;
mod group_pin_types;
pub use group_handle::{group_change_is_repeatable, GroupAccount};
pub use group_pin_types::{GroupPin, GroupPinLimit, GroupPinList, GroupPinRequest};
mod loop_counts;
mod qr_image;
pub use loop_counts::{
    ControlProjection, LoopGuard, LoopKind, LoopSnapshot, PositionSaveCounts, PositionSaveLabel,
    SyncWork,
};
pub use qr_image::{qr_png, GroupQrImage};
mod links;
pub use links::{LinkCard, ShareSendRequest};
mod music_cards;
pub use music_cards::{LinkMusic, MusicSendRequest, SUBTYPE_MUSIC_VIDEO};
mod coordinates;
mod locations;
pub use locations::{LocationCard, LocationCoordinateSystem, LocationSendRequest};
mod media;
pub use media::{preview_account_trim_offline, trim_account_store_offline};
mod media_handle;
pub use media_handle::MediaAccount;
mod message_enrichment;
mod message_search;
pub use message_search::{MAX_MESSAGE_SEARCH_SCAN_BYTES, MAX_MESSAGE_SEARCH_SCAN_ROWS};
mod message_summary;
mod message_summary_text;
pub use message_summary::{
    CallMedia, CallOutcome, ChannelsLiveStatus, ContactCardKind, GroupNoteEntry, MessageSummary,
    OfficialAccountArticleItem, RedPacketScene, RedPacketStatus, SplitBillInvolvement,
    TemplateNotificationField, TransferStatus,
};
mod mention_send;
#[cfg(test)]
mod mini_program_card_tests;
mod mini_program_cards;
pub use mini_program_cards::MiniProgramCard;
mod mini_programs;
pub use mini_programs::{
    MiniProgram, MiniProgramDomains, MiniProgramPackage, MiniProgramRelease, MiniProgramSubpackage,
    MINI_PROGRAM_WHOLE_PACKAGE,
};
mod moments;
mod moments_album;
mod moments_comments;
pub use moments_comments::MomentCommentInput;
mod moments_media;
pub use moments_media::{
    etag_matches, parse_byte_range_u64, MomentMediaRangeRequest, MomentMediaStream,
    MomentStreamBody,
};
mod moments_feed_status;
mod moments_notices;
mod moments_video_stream;
pub use moments_notices::MomentNoticeQuery;
mod moments_reactions;
mod moments_sync;
pub use moments::MomentQuery;
mod moments_post_card_types;
mod moments_post_types;
mod moments_types;
pub use moments_post_card_types::*;
pub use moments_post_types::*;
pub use moments_types::*;
pub mod moments_upstream;
mod moments_view;
mod official_account_manage;
mod official_account_menus;
mod official_account_messages;
mod official_account_search;
mod official_account_types;
mod official_accounts;
pub use mention_send::{TextMentionPosition, TextMentions};
pub use official_account_manage::{
    FollowOfficialAccountRequest, OfficialAccountSearchRequest, OfficialAccountSearchResult,
    OfficialAccountStarRequest,
};
pub use official_account_menus::{
    OfficialAccountMenu, OfficialAccountMenuClickRequest, OfficialAccountNoticeTemplate,
    OfficialAccountNotices,
};
pub use official_accounts::{
    OfficialAccount, OfficialAccountFeed, OfficialAccountFeedItem, OfficialAccountFeedQuery,
    OfficialAccountKind, OfficialAccountList, OfficialAccountMenuItem, OfficialAccountMenuItemKind,
    OfficialAccountSubMenuItem, OfficialAccountsQuery,
};
/// Official `htmlid` value marking a Favorites note's HTML/Markdown body entry.
pub use wechat_protocol::favorites::NOTE_BODY_HTML_ID as FAVORITE_NOTE_BODY_HTML_ID;
/// Official per-file size limit for Favorites notes (200 MiB).
pub use wechat_protocol::favorites::NOTE_FILE_SIZE_LIMIT as FAVORITE_NOTE_FILE_SIZE_LIMIT;
/// What to do with a received transfer, for [`Core::act_on_transfer`].
pub use wechat_protocol::payments::TransferAction;
mod transfer_result;
pub use transfer_result::{TransferActionOutcome, TransferActionResult, TransferRefusal};
mod red_packet_result;
pub use red_packet_result::{
    RedPacketClaimRecord, RedPacketDetail, RedPacketKind, RedPacketOpenOutcome,
    RedPacketOpenResult, RedPacketQuery, RedPacketRefusal, RedPacketView,
};
pub mod media_types;
#[cfg(test)]
mod native_compat_tests;
mod own_profile;
mod own_profile_types;
mod pagination;
mod text_status_types;
mod unsafe_projections_types;
mod unsafe_pushes_types;
mod unsafe_rpc_types;
pub use own_profile::{
    OwnCoverImage, OwnProfileCover, OwnProfileGender, OwnProfilePatchInput, OwnProfileRegion,
    OwnProfileView, OwnQrCodeStyle, OwnQrImage,
};
pub use text_status_types::{
    OwnTextStatus, OwnTextStatusClearResult, OwnTextStatusView, SetOwnTextStatusInput,
    TextStatusIcon, TextStatusIconCatalog, TextStatusIconGroup, TextStatusVisibility,
    CUSTOM_TEXT_STATUS_ICON_ID, MAX_CUSTOM_ICON_LABEL_UNITS,
};
pub use unsafe_projections_types::{
    UnsafeMessageProjectionRequest, UnsafeMessageProjectionResponse,
    UnsafeMessageProjectionUndoResponse, ALLOWED_UNSAFE_PROJECTION_MESSAGE_TYPES,
    MAX_UNSAFE_PROJECTION_CONTENT_BYTES, MAX_UNSAFE_PROJECTION_PUSH_ID_BYTES,
    MAX_UNSAFE_PROJECTION_SOURCE_BYTES, MAX_UNSAFE_PROJECTION_SUMMARY_BYTES, UNSAFE_LOCAL_ORIGIN,
};
pub use unsafe_pushes_types::{
    UnsafeMessageRawResponse, UnsafePushAckOutcome, UnsafePushAckRequest, UnsafePushAckResponse,
    UnsafePushDetailResponse, UnsafePushItem, UnsafePushItemState, UnsafePushListQuery,
    UnsafePushListResponse, UnsafePushSource, UnsafePushState, UnsafePushStreamBatch,
    UnsafePushStreamCaughtUp, UnsafePushStreamEvent, UnsafePushStreamHello,
    MAX_UNSAFE_PUSH_SSE_INLINE_BYTES,
};
pub use unsafe_rpc_types::{
    UnsafeRpcAlreadySubmitted, UnsafeRpcBaseRequestMode, UnsafeRpcEnvelopeRejected,
    UnsafeRpcPriorState, UnsafeRpcRequest, UnsafeRpcResponse, UnsafeRpcTransport,
    DEFAULT_UNSAFE_RPC_TIMEOUT_SECONDS,
};
/// Prepared Moments cover thumbnail and full-resolution image pair.
pub use wechat_media::PreparedMomentsCover;
/// Maximum raw image upload size accepted for own avatar and Moments cover updates (10 MiB).
pub use wechat_media::MAX_PROFILE_IMAGE_INPUT_BYTES;
pub use wechat_protocol::validate_contact_description;
mod pats;
mod recall_window;
pub use pats::PatSendRequest;
pub use recall_window::{RecallExpired, RecallLimit};
mod payments;
mod peer_classification;
#[cfg(test)]
mod peer_classification_tests;
pub use peer_classification::{
    ContactGender, PeerApplication, PeerBusinessKind, PeerCategory, PeerClassification,
    PeerNamespace, PeerOpenIm, PeerOpenImAction, PeerOpenImCustomInfo, PeerWording,
};
mod profile;
mod profile_databases;
mod quote_send;
mod quotes;
mod read_view;
pub use read_view::{ReadTimings, READERS_PER_ACCOUNT};
mod contact_handle;
mod long_link;
mod readonly_summaries;
pub use contact_handle::{ContactAccount, ContactRemarkImage};
mod sticker_control;
mod sticker_handle;
mod sticker_metadata_cache;
pub use sticker_handle::{StickerAccount, StickerId, StickerPackId, StickerPreparationId};
mod sticker_types;
mod stickers;
pub use quote_send::{resolve_partial_quote_text, QuotePartialSelection, QuoteSendReference};
pub use sticker_types::*;
mod message_sessions;
mod recall_evidence;
mod recalls;
mod system_notices;
mod template_notices;
mod thread_summaries;
mod thread_unread;
pub use thread_unread::{ThreadUnreadMark, ThreadUnreadSyncState};
mod transfer_list;
pub use transfer_list::TransferDirection;
mod typing;
pub use typing::{
    is_typing_supported_thread, TypingDeliveryStatus, TypingMode, TypingSendRequest, TypingUpdate,
};

pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    use anyhow::Context;
    tokio::task::spawn_blocking(f)
        .await
        .context("account worker stopped")?
}
#[cfg(test)]
mod test_network_guard;
mod upload_notices;
pub use media_types::*;
mod runtime;
pub mod upstream;
mod xml_writer;
pub use pagination::*;
pub use profile::*;
pub use runtime::*;
pub use wechat_store::{Account, Store};
