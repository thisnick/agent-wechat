//! Simulation and bootstrap dispatch. NativeClient owns live account state;
//! Core retains daemon permissions, journals and official-profile integration.
use crate::async_bridge::block_on;
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use anyhow::{bail, ensure, Context, Result};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use wechat_error::codes;
use wechat_protocol::{
    media_send::MediaSendResult,
    push::Notification,
    transport::{
        DestinationPolicy, HttpTransport, NativeHttpTransport, ProtocolTransport, SystemClock,
    },
    wire::{Heartbeat, SyncBatch, TextSendResult},
    AccountState, DeviceProfile, LoginAttempt, LoginStatus, NativeClient, NativeOptions,
};

pub const SIMULATOR_MARKER: &str = ".agent-wechat-simulator";
pub const SIMULATOR_MARKER_CONTENT: &str = "agent-wechat-simulator-v1\n";

#[path = "upstream_media.rs"]
pub mod media;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UpstreamKind {
    Native,
    Simulator,
}

/// An issued challenge retains its transport state across poll failures.
pub trait LoginChallenge: Send {
    fn qr_png(&self) -> &[u8];
    fn expires_at(&self) -> u32;
    fn lan_login_state(&self) -> Option<&'static str> {
        None
    }
    fn poll(
        &mut self,
        deadline: Instant,
        cancelled: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Result<LoginStatus>;
    fn complete(&mut self) -> Result<AccountState>;
    fn refresh(&self) -> Result<Box<dyn LoginChallenge>>;
}

/// Final admission check run once, immediately before a text send is handed to
/// transport. It may run on another thread than the caller's.
pub type TextSendGuard = Box<dyn FnOnce() -> Result<()> + Send + 'static>;

/// Notifications remain hints; Core performs and commits the corresponding sync.
pub trait PushConnection: Send {
    fn heartbeat(&mut self, state: &mut AccountState, cursor: &[u8]) -> Result<Heartbeat>;
    fn sync(&mut self, state: &mut AccountState, cursor: &[u8], scene: u32) -> Result<SyncBatch>;
    fn poll(&mut self, timeout: Duration) -> Result<Option<Notification>>;
    /// Whether this connection can carry sticker pieces on its long link.
    fn sends_sticker_chunks(&self) -> bool {
        false
    }
    /// Sticker piece size on this connection. Its mailbox records it, passes it
    /// to every `send_sticker_chunk` call and validates each reply with it.
    fn sticker_chunk_size(&self) -> wechat_protocol::sticker_send::StickerChunkSize {
        wechat_protocol::sticker_send::StickerChunkSize::Standard
    }
    /// Submit one journaled sticker piece on this connection, encoded with
    /// `size`, the limit its reply is then validated against, optionally
    /// carrying a compact reply reference.
    fn send_sticker_chunk(
        &mut self,
        _chunk: &wechat_protocol::sticker_send::StickerSendChunk<'_>,
        _size: wechat_protocol::sticker_send::StickerChunkSize,
        _quote: Option<wechat_protocol::media_send::MediaQuote>,
    ) -> Result<Vec<u8>> {
        bail!(codes::UNSUPPORTED_SIMULATOR_OPERATION)
    }
    /// Send a one-way typing or voice-recording indicator frame on this long link.
    fn send_typing(
        &mut self,
        _status: wechat_protocol::typing::TypingStatus,
        _receiver: &str,
        _ticket: &[u8],
    ) -> Result<()> {
        bail!(codes::UNSUPPORTED_SIMULATOR_OPERATION)
    }
}

/// Simulation implements decoded operations explicitly. All remaining native
/// operations fail closed through `native`, including secondary media paths.
pub trait Upstream: Send + Sync {
    fn kind(&self) -> UpstreamKind;
    /// Native account dispatch is supplied by Core; simulators implement decoded operations.
    fn uses_account_owner(&self) -> bool {
        false
    }
    fn group_mutation_raw(
        &self,
        _state: &mut AccountState,
        _request: &wechat_protocol::GroupRpc,
    ) -> Result<Vec<u8>> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Contact edits (privacy, remark, removal, friend requests) as raw service replies.
    fn contact_rpc_raw(
        &self,
        _state: &mut AccountState,
        _request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Execute one raw authenticated short-link request with a final pre-submission guard.
    fn raw_authenticated_rpc_guarded(
        &self,
        _state: &mut AccountState,
        _request: wechat_protocol::RawRpcRequest,
        _before_submit: TextSendGuard,
    ) -> Result<wechat_protocol::RawRpcReply> {
        bail!(unavailable(self.kind()))
    }
    /// Pin or unpin one group message (CGI 11965), as the raw service reply.
    fn group_pin_change_raw(
        &self,
        _state: &mut AccountState,
        _room: &str,
        _change: &wechat_protocol::GroupPinChange,
    ) -> Result<Vec<u8>> {
        bail!(unavailable(self.kind()))
    }
    fn group_qr_code_raw(&self, _state: &mut AccountState, _room: &str) -> Result<Vec<u8>> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Fetch the logged-in account's raw `getprofile` (CGI 302) reply.
    fn own_profile_raw(&self, _state: &mut AccountState) -> Result<Vec<u8>> {
        bail!(unavailable(self.kind()))
    }
    /// Submit one or more personal-profile oplog operations via CGI 681 and
    /// return the raw protobuf reply bytes.
    fn own_profile_oplog_raw(
        &self,
        _state: &mut AccountState,
        _ops: &[wechat_protocol::own_profile::OwnProfileOplog],
    ) -> Result<Vec<u8>> {
        bail!(unavailable(self.kind()))
    }
    /// Upload a prepared JPEG or PNG as the account's own avatar via CGI 157.
    fn upload_own_avatar(
        &self,
        _state: &mut AccountState,
        _image_bytes: &[u8],
    ) -> Result<wechat_protocol::own_profile::UploadedAvatar> {
        bail!(unavailable(self.kind()))
    }
    /// Fetch or reset (`reset = true`) the account's own QR code via CGI 168.
    fn own_qr_code_raw(
        &self,
        _state: &mut AccountState,
        _style: wechat_protocol::own_profile::OwnQrCodeStyle,
        _reset: bool,
        _current_url: Option<&str>,
    ) -> Result<Vec<u8>> {
        bail!(unavailable(self.kind()))
    }
    /// Download the account's own Moments cover image from an approved cover URL.
    fn download_own_cover(&self, _state: &mut AccountState, _url: &str) -> Result<Vec<u8>> {
        bail!(unavailable(self.kind()))
    }
    /// Upload prepared Moments cover images and publish the `contentStyle=7`
    /// cover object, returning its `SnsObject` ID.
    fn upload_own_cover(
        &self,
        _state: &mut AccountState,
        _prepared: &wechat_media::PreparedMomentsCover,
        _offset: i32,
    ) -> Result<u64> {
        bail!(unavailable(self.kind()))
    }
    /// Ask WeChat to authorize a web address for the account (`geta8key` family). The
    /// reply is credential material and stays inside the daemon.
    fn resolve_web_a8key(
        &self,
        _state: &mut AccountState,
        _request: &wechat_protocol::webview_a8key::WebA8KeyRequest,
    ) -> Result<wechat_protocol::webview_a8key::WebA8KeyResponse> {
        bail!(unavailable(self.kind()))
    }
    /// Read a Mini Program's public information by AppID.
    fn mini_program_info(
        &self,
        _state: &mut AccountState,
        _app_id: &str,
    ) -> Result<wechat_protocol::miniprogram::MiniProgramInfo> {
        bail!(unavailable(self.kind()))
    }
    /// Ask where to download the whole package of a Mini Program's released version.
    fn mini_program_package_link(
        &self,
        _state: &mut AccountState,
        _app_id: &str,
        _version: u32,
        _md5: &str,
    ) -> Result<wechat_protocol::miniprogram::MiniProgramPackageLink> {
        bail!(unavailable(self.kind()))
    }
    /// Fetch an Official Account's public attributes (`bizattrsync`).
    fn sync_official_account_attributes(
        &self,
        _state: &mut AccountState,
        _username: &str,
        _last_attr_version: &[u8],
    ) -> Result<wechat_protocol::official_accounts::BizAttrSyncReply> {
        bail!(unavailable(self.kind()))
    }
    /// Query read-only subscribe-message settings for an Official Account (`subscribemsg`, CGI 2920).
    fn official_account_notices(
        &self,
        _state: &mut AccountState,
        _username: &str,
        _action: wechat_protocol::official_accounts::SubscribeMsgReadAction,
    ) -> Result<wechat_protocol::official_accounts::SubscribeMsgReply> {
        bail!(unavailable(self.kind()))
    }
    fn group_detail_raw(&self, _state: &mut AccountState, _room: &str) -> Result<Vec<u8>> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn lookup_room_raw(
        &self,
        _state: &mut AccountState,
        _room: &str,
        _version: u32,
    ) -> Result<Vec<u8>> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn lookup_room_receipt(
        &self,
        _state: &mut AccountState,
        _room: &str,
        _version: u32,
    ) -> Result<wechat_protocol::MetadataReply<wechat_protocol::RoomRoster>> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn validate_state(&self, state: &AccountState) -> Result<()> {
        state.validate()
    }
    fn native(&self, _options: NativeOptions) -> Result<NativeClient> {
        bail!(codes::UNSUPPORTED_SIMULATOR_OPERATION)
    }
    /// The async transport native account owners and login clients use.
    /// Simulators have none.
    fn protocol_transport(&self) -> Option<ProtocolTransport> {
        None
    }
    /// HTTP transport for media URLs carried in messages (avatars, stickers,
    /// link thumbnails, Enterprise WeChat media, Channels videos) and Official
    /// Account article pages: native sessions connect only to checked public
    /// addresses, while simulators return `None` or a fixture-only transport.
    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        None
    }
    fn start_qr_login(
        &self,
        _account: &str,
        options: NativeOptions,
        device: DeviceProfile,
        computer_name: &str,
        key_info: &[u8],
    ) -> Result<Box<dyn LoginChallenge>> {
        let client = self.native(options)?;
        let attempt =
            block_on(client.start_profile_qr_login_async(device, computer_name, key_info))?;
        Ok(Box::new(NativeChallenge { client, attempt }))
    }
    fn start_saved_device_login(
        &self,
        _account: &str,
        state: &AccountState,
        computer_name: &str,
    ) -> Result<Box<dyn LoginChallenge>> {
        let client = self.native(NativeOptions::default())?;
        let attempt = block_on(client.start_saved_device_login_async(state, computer_name))?;
        Ok(Box::new(NativeChallenge { client, attempt }))
    }
    #[allow(clippy::too_many_arguments)]
    fn start_profile_saved_device_login(
        &self,
        options: NativeOptions,
        device: &DeviceProfile,
        username: &str,
        auto_auth_key: &[u8],
        cookie: &[u8],
        key_info: &[u8],
        computer_name: &str,
    ) -> Result<Box<dyn LoginChallenge>> {
        let client = self.native(options)?;
        let attempt = block_on(client.start_profile_saved_device_login_async(
            device,
            username,
            auto_auth_key,
            cookie,
            key_info,
            computer_name,
        ))?;
        Ok(Box::new(NativeChallenge { client, attempt }))
    }
    fn renew_session(&self, _state: &AccountState, _computer_name: &str) -> Result<AccountState> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn heartbeat(&self, _state: &mut AccountState, _cursor: &[u8]) -> Result<Heartbeat> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn sync(&self, _state: &mut AccountState, _cursor: &[u8]) -> Result<SyncBatch> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Read the account's Favorites storage usage (CGI 438).
    fn favorites_info(
        &self,
        _state: &mut AccountState,
    ) -> Result<wechat_protocol::favorites::FavoritesInfo> {
        bail!(unavailable(self.kind()))
    }
    /// Read one page of a Favorites sync stream from `key` (CGI 400).
    fn favorites_sync_page(
        &self,
        _state: &mut AccountState,
        _selector: wechat_protocol::favorites::FavoriteSyncSelector,
        _key: &[u8],
        _scene: wechat_protocol::favorites::FavoriteSyncScene,
    ) -> Result<wechat_protocol::favorites::FavoriteSyncPage> {
        bail!(unavailable(self.kind()))
    }
    /// Read the details of up to 50 Favorites items (CGI 402).
    fn favorites_batch_get(
        &self,
        _state: &mut AccountState,
        _ids: &[u32],
    ) -> Result<wechat_protocol::favorites::FavoriteBatch> {
        bail!(unavailable(self.kind()))
    }
    /// Send a Moments request: a feed or album page or one post (CGI 211, 212,
    /// 210), a sync (CGI 214), a like or comment (CGI 213), an unlike or
    /// comment deletion (CGI 218), a new post (CGI 209), deleting this
    /// account's own post (CGI 218) or the upload routes (CGI 379).
    fn moments(
        &self,
        _state: &mut AccountState,
        _request: &MomentsRequest,
    ) -> Result<MomentsReply> {
        bail!(unavailable(self.kind()))
    }
    /// Download a Moments video or a video post's thumbnail through the
    /// Moments CDN on `routes` (command 10005, over TLS).
    fn moments_cdn_download(
        &self,
        _routes: &wechat_protocol::moments::SnsCdnRoutes,
        _source: &wechat_protocol::moments::SnsMediaSource,
        _target: wechat_protocol::moments::SnsDownloadTarget,
    ) -> Result<(
        wechat_protocol::moments::SnsMediaReply,
        wechat_protocol::moments::SnsCdnDownloadNotes,
    )> {
        bail!(unavailable(self.kind()))
    }
    /// Upload one Moments photo or video to the Moments CDN on `routes`,
    /// sending each request once.
    fn moments_upload(
        &self,
        _routes: &wechat_protocol::moments::SnsCdnRoutes,
        _upload: &wechat_protocol::moments::SnsUpload,
    ) -> Result<wechat_protocol::moments::SnsUploaded> {
        bail!(unavailable(self.kind()))
    }
    /// Whether [`Self::moments`] answers Moments requests. The native
    /// upstream does; a simulator that implements it says so.
    fn answers_moments(&self) -> bool {
        self.kind() == UpstreamKind::Native
    }
    /// Whether WeCom (OpenIM) sync (CGI 810), resource (CGI 453) and exact
    /// lookup (CGI 881) requests are answered. The native upstream does; a
    /// simulator that implements them says so.
    fn answers_openim(&self) -> bool {
        self.kind() != UpstreamKind::Simulator
    }
    /// Whether [`Self::favorites_info`] and the other Favorites methods answer
    /// Favorites requests. The native upstream does; a simulator that
    /// implements them says so.
    fn answers_favorites(&self) -> bool {
        self.kind() == UpstreamKind::Native
    }
    /// Download a Moments photo, video or thumbnail from the simulator.
    /// Native upstreams return `Ok(None)` and use the Moments CDN or HTTPS path.
    fn simulator_moment_media(
        &self,
        _state: &mut AccountState,
        _source: &wechat_protocol::moments::SnsMediaSource,
        _variant: wechat_profile::MomentMediaVariant,
    ) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    /// Delete up to 10 Favorites items (CGI 403). Sent once; a lost reply is
    /// an unknown outcome.
    fn favorites_delete(
        &self,
        _state: &mut AccountState,
        _ids: &[u32],
    ) -> Result<wechat_protocol::favorites::FavoriteChangeReply> {
        bail!(unavailable(self.kind()))
    }
    /// Add tags to Favorites items and remove them (CGI 6983). Sent once.
    fn favorites_bind_tags(
        &self,
        _state: &mut AccountState,
        _bindings: &[wechat_protocol::favorites::FavoriteTagBinding],
    ) -> Result<wechat_protocol::favorites::FavoriteChangeReply> {
        bail!(unavailable(self.kind()))
    }
    /// Rename Favorites tags (CGI 6926). Sent once.
    fn favorites_rename_tags(
        &self,
        _state: &mut AccountState,
        _renames: &[wechat_protocol::favorites::FavoriteTagRename],
    ) -> Result<wechat_protocol::favorites::FavoriteChangeReply> {
        bail!(unavailable(self.kind()))
    }
    /// Delete Favorites tags (CGI 6919). Sent once.
    fn favorites_delete_tags(
        &self,
        _state: &mut AccountState,
        _ids: &[u32],
    ) -> Result<wechat_protocol::favorites::FavoriteChangeReply> {
        bail!(unavailable(self.kind()))
    }
    /// Star a Favorites item, or take its star away (CGI 14387). Sent once.
    fn favorites_star(
        &self,
        _state: &mut AccountState,
        _id: u32,
        _starred: bool,
    ) -> Result<wechat_protocol::favorites::FavoriteChangeReply> {
        bail!(unavailable(self.kind()))
    }
    /// Add a Favorites item (CGI 401). Sent once; a lost reply is an unknown
    /// outcome, and a repeat carries the same client ID.
    fn favorites_add(
        &self,
        _state: &mut AccountState,
        _request: &wechat_protocol::favorites::FavoriteAddRequest,
    ) -> Result<wechat_protocol::favorites::FavoriteAddReply> {
        bail!(unavailable(self.kind()))
    }
    /// Ask whether Favorites files are already on the Favorites CDN (CGI 8756).
    fn favorites_check_fast_upload(
        &self,
        _state: &mut AccountState,
        _checks: &[wechat_protocol::favorites::FavoriteFastUploadCheck],
    ) -> Result<Vec<wechat_protocol::favorites::FavoriteFastUploadResult>> {
        bail!(unavailable(self.kind()))
    }
    /// Upload one file to the Favorites CDN storage, on the account's CDN.
    fn favorites_upload(
        &self,
        state: &mut AccountState,
        prepared: &wechat_protocol::favorites::PreparedFavoriteSource,
    ) -> Result<wechat_protocol::favorites::FavoriteCdnFile> {
        self.media_transport_route(state, None)?
            .upload_favorite(prepared)
    }
    /// Move a Favorites item's time (CGI 426, update-time index). Sent once.
    fn favorites_touch(
        &self,
        _state: &mut AccountState,
        _id: u32,
        _update_time: u32,
    ) -> Result<wechat_protocol::favorites::FavoriteTouchReply> {
        bail!(unavailable(self.kind()))
    }
    /// Replace a Favorites item's whole XML (CGI 426, replace-object index),
    /// as an edited note is saved. Sent once.
    fn favorites_edit(
        &self,
        _state: &mut AccountState,
        _id: u32,
        _xml: &str,
    ) -> Result<wechat_protocol::favorites::FavoriteEditReply> {
        bail!(unavailable(self.kind()))
    }
    fn logout(&self, _state: &mut AccountState) -> Result<(bool, i32)> {
        bail!(unavailable(self.kind()))
    }
    fn send_text(
        &self,
        _state: &mut AccountState,
        _destination: &str,
        _content: &str,
        _created_at: u32,
        _client_message_id: u32,
    ) -> Result<TextSendResult> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn send_text_with_source(
        &self,
        _state: &mut AccountState,
        _destination: &str,
        _content: &str,
        _created_at: u32,
        _client_message_id: u32,
        _source: &str,
    ) -> Result<TextSendResult> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn send_text_guarded(
        &self,
        state: &mut AccountState,
        destination: &str,
        content: &str,
        created_at: u32,
        client_message_id: u32,
        before_submit: TextSendGuard,
    ) -> Result<TextSendResult> {
        before_submit()?;
        self.send_text(state, destination, content, created_at, client_message_id)
    }
    fn send_quote(
        &self,
        _state: &mut AccountState,
        _destination: &str,
        _client_id: &str,
        _created_at: u32,
        _content: &str,
        _source: Option<&str>,
    ) -> Result<MediaSendResult> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn send_share(
        &self,
        _state: &mut AccountState,
        _destination: &str,
        _client_id: &str,
        _created_at: u32,
        _content: &str,
    ) -> Result<MediaSendResult> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn send_contact_card(
        &self,
        _state: &mut AccountState,
        _destination: &str,
        _content: &str,
        _msg_type: u32,
        _created_at: u32,
        _client_message_id: u32,
    ) -> Result<TextSendResult> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn send_location(
        &self,
        _state: &mut AccountState,
        _destination: &str,
        _content: &str,
        _created_at: u32,
        _client_message_id: u32,
    ) -> Result<TextSendResult> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Send one app message with AppMsg field 12 (msgsource), as a Group Note is sent, and
    /// return the result with the server create time of an accepted message.
    fn send_app_msg_with_source(
        &self,
        _state: &mut AccountState,
        _params: &wechat_protocol::forward::AppMsgSendParams,
        _msg_source: Option<&str>,
    ) -> Result<(MediaSendResult, Option<u32>)> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Send one pat (CGI 849). A lost reply is an uncertain outcome.
    fn send_pat(
        &self,
        _state: &mut AccountState,
        _chat: &str,
        _patted: &str,
        _client_id: &str,
    ) -> Result<wechat_protocol::pat::SendPatResponse> {
        bail!(if self.kind() == UpstreamKind::Simulator {
            codes::UNSUPPORTED_SIMULATOR_OPERATION
        } else {
            codes::ACCOUNT_RUNTIME_REQUIRED
        })
    }
    /// Inspect a red packet's cover status (`receivewxhb`, CGI 1581).
    fn receive_red_packet(
        &self,
        _state: &mut AccountState,
        _red_packet: &wechat_protocol::red_packets::RedPacketRef,
    ) -> Result<wechat_protocol::red_packets::RedPacketReceiveReply> {
        bail!(unavailable(self.kind()))
    }
    /// Open a red packet (`openwxhb`, CGI 1685). Sent at most once.
    fn open_red_packet(
        &self,
        _state: &mut AccountState,
        _request: &wechat_protocol::red_packets::RedPacketOpenRequest,
    ) -> Result<wechat_protocol::red_packets::RedPacketOpenReply> {
        bail!(unavailable(self.kind()))
    }
    /// Create a reminder for one chat message and return its ID (CGI 525).
    fn create_message_reminder(
        &self,
        _state: &mut AccountState,
        _input: &wechat_protocol::message_reminders::MessageReminderInput,
    ) -> Result<String> {
        bail!(unavailable(self.kind()))
    }
    /// Remove one message reminder by its ID (CGI 525).
    fn remove_message_reminder(&self, _state: &mut AccountState, _id: &str) -> Result<()> {
        bail!(unavailable(self.kind()))
    }
    /// List the message reminders that haven't fired yet (CGI 866).
    fn message_reminders(
        &self,
        _state: &mut AccountState,
    ) -> Result<Vec<wechat_protocol::message_reminders::PendingMessageReminder>> {
        bail!(unavailable(self.kind()))
    }
    /// Fetch active personal text-status icons (CGI 4255).
    fn fetch_text_status_icons(
        &self,
        _state: &mut AccountState,
        _active_at: Option<u32>,
    ) -> Result<wechat_protocol::text_status::TextStatusIconCatalog> {
        bail!(unavailable(self.kind()))
    }
    /// Fetch recent own personal text-status entries (CGI 4245).
    fn fetch_text_status_histories(
        &self,
        _state: &mut AccountState,
        _limit: u32,
    ) -> Result<Vec<wechat_protocol::text_status::TextStatusEntry>> {
        bail!(unavailable(self.kind()))
    }
    /// Publish or replace the logged-in account's 24-hour personal text status (CGI 5293).
    fn publish_text_status(
        &self,
        _state: &mut AccountState,
        _input: &wechat_protocol::text_status::PublishTextStatusInput,
    ) -> Result<wechat_protocol::text_status::TextStatusEntry> {
        bail!(unavailable(self.kind()))
    }
    /// End the logged-in account's active 24-hour personal text status (CGI 5967, `scene = 1`).
    fn clear_text_status(&self, _state: &mut AccountState, _status_id: &str) -> Result<()> {
        bail!(unavailable(self.kind()))
    }
    /// Translate texts to another language (CGI 631).
    fn translate_texts(
        &self,
        _state: &mut AccountState,
        _items: &[wechat_protocol::msg_translate::TranslateTextInput],
        _target_lang: &str,
    ) -> Result<wechat_protocol::msg_translate::TranslateReply> {
        bail!(unavailable(self.kind()))
    }
    /// Detect the language of a text (CGI 15957).
    fn detect_text_language(
        &self,
        _state: &mut AccountState,
        _text: &str,
    ) -> Result<wechat_protocol::msg_translate::TextLangDetectReply> {
        bail!(unavailable(self.kind()))
    }
    /// Ask whether WeChat has a voice note's text or wants its audio (CGI 546).
    fn check_voice_trans(
        &self,
        _state: &mut AccountState,
        _input: &wechat_protocol::voice_trans::VoiceTransInput,
    ) -> Result<wechat_protocol::voice_trans::CheckVoiceReply> {
        bail!(unavailable(self.kind()))
    }
    /// Upload part of a voice note for transcription (CGI 547).
    fn upload_voice_for_trans(
        &self,
        _state: &mut AccountState,
        _input: &wechat_protocol::voice_trans::VoiceTransInput,
        _start: u32,
        _len: u32,
    ) -> Result<wechat_protocol::voice_trans::UploadVoiceTransReply> {
        bail!(unavailable(self.kind()))
    }
    /// Read the text recognised so far for a voice note (CGI 548).
    fn get_voice_trans_result(
        &self,
        _state: &mut AccountState,
        _voice_id: &str,
    ) -> Result<wechat_protocol::voice_trans::VoiceTransResult> {
        bail!(unavailable(self.kind()))
    }
    /// Query a red packet's receipt totals and claim records (`qrydetailwxhb`, CGI 1585).
    fn query_red_packet_detail(
        &self,
        _state: &mut AccountState,
        _request: &wechat_protocol::red_packets::RedPacketDetailRequest,
    ) -> Result<wechat_protocol::red_packets::RedPacketDetailReply> {
        bail!(unavailable(self.kind()))
    }
    fn send_app_msg(
        &self,
        _state: &mut AccountState,
        _params: &wechat_protocol::forward::AppMsgSendParams,
    ) -> Result<MediaSendResult> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn media_transport_route(
        &self,
        _state: &mut AccountState,
        _route: Option<wechat_protocol::media::LargeCdnRoute>,
    ) -> Result<Box<dyn media::MediaTransport>> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Fetch a CDN configuration (normal or large-file/large-video route) for
    /// range-streaming decryption without allocating a transfer transport.
    fn resolve_cdn_config(
        &self,
        _state: &mut AccountState,
        _route: Option<wechat_protocol::media::LargeCdnRoute>,
    ) -> Result<wechat_protocol::media::CdnConfig> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn submit_media(
        &self,
        _state: &mut AccountState,
        _input: media::MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn download_voice(
        &self,
        _state: &mut AccountState,
        _server_id: u64,
        _length: u32,
        _offset: u32,
    ) -> Result<wechat_protocol::wire::VoiceChunk> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn download_app_attach(
        &self,
        _state: &mut AccountState,
        _request: &wechat_protocol::AppAttachRequest,
    ) -> Result<wechat_protocol::AppAttachChunk> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    fn notify_read(
        &self,
        _state: &mut AccountState,
        _notification: &wechat_protocol::SessionReadNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Sync per-contact typing tickets (`bypinfosynctypingcontactticket`, CGI 17849).
    fn sync_typing_tickets(
        &self,
        _state: &mut AccountState,
        _synckey: u64,
        _scene: u32,
    ) -> Result<wechat_protocol::typing::TypingTicketSyncReply> {
        bail!(unavailable(self.kind()))
    }
    /// Direct typing delivery used by the local simulator without polling a long-link mailbox.
    fn send_typing_direct(
        &self,
        _state: &mut AccountState,
        _status: wechat_protocol::typing::TypingStatus,
        _receiver: &str,
        _ticket: &[u8],
    ) -> Result<()> {
        bail!(unavailable(self.kind()))
    }
    /// Tell other devices of this account that a conversation was marked
    /// unread, or read without naming a message (`statusnotify`, CGI 251).
    fn notify_session_mark(
        &self,
        _state: &mut AccountState,
        _notification: &wechat_protocol::SessionMarkNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        bail!(unavailable(self.kind()))
    }
    /// Tell other devices of this account that Moments notices were read
    /// (`statusnotify`, CGI 251, opcode 7).
    fn notify_moment_notices_read(
        &self,
        _state: &mut AccountState,
        _notification: &wechat_protocol::MomentNoticesReadNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        bail!(unavailable(self.kind()))
    }
    fn lookup_contacts_raw(&self, _state: &mut AccountState, _ids: &[String]) -> Result<Vec<u8>> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Fetch one known OpenIM identity using optional group and ticket context.
    fn lookup_openim_contact_raw(
        &self,
        _state: &mut AccountState,
        _username: &str,
        _room: Option<&str>,
        _ticket: Option<&str>,
    ) -> Result<Vec<u8>> {
        bail!(codes::UNSUPPORTED_OPENIM_CONTACT_LOOKUP)
    }
    /// Download a shared Moments post's cover from an `https://` address on
    /// a public host: at most 8 MiB, an image, no redirect followed.
    fn download_moment_cover(&self, address: &str) -> Result<Vec<u8>> {
        require_native(self.kind())?;
        ensure!(
            address.starts_with("https://"),
            codes::INVALID_MOMENT_COVER_URL
        );
        let http = public_media_http(self)?;
        block_on(wechat_protocol::media::fetch_link_thumbnail_async(
            address,
            &*http,
            |_, _| Ok(()),
        ))
    }
    fn download_avatar(&self, _state: &mut AccountState, source: &str) -> Result<Vec<u8>> {
        require_native(self.kind())?;
        let http = public_media_http(self)?;
        block_on(wechat_protocol::media::download_advertised_avatar_async(
            source, &*http,
        ))
    }
    /// Download a contact's private remark image over verified HTTPS.
    fn download_contact_remark_image(
        &self,
        _state: &mut AccountState,
        address: &str,
    ) -> Result<Vec<u8>> {
        require_native(self.kind())?;
        let http = public_media_http(self)?;
        block_on(wechat_protocol::download_contact_remark_image_async(
            address, &*http,
        ))
    }
    fn download_sticker(
        &self,
        _state: &mut AccountState,
        descriptor: &wechat_protocol::media::StickerDescriptor,
        progress: media::Progress<'_>,
    ) -> Result<(Vec<u8>, wechat_protocol::media::ImageInspection)> {
        require_native(self.kind())?;
        let http = public_media_http(self)?;
        block_on(wechat_protocol::media::fetch_sticker_async(
            descriptor,
            &*http,
            &*media_clock(self),
            progress,
        ))
    }
    fn download_tp_media(
        &self,
        descriptor: &wechat_protocol::media::TpMediaDescriptor,
        progress: media::Progress<'_>,
    ) -> Result<wechat_protocol::media::DownloadedMedia> {
        require_native(self.kind())?;
        let http = public_media_http(self)?;
        block_on(wechat_protocol::media::fetch_tp_media_async(
            descriptor,
            &*http,
            &*media_clock(self),
            progress,
        ))
    }
    fn download_tp_media_to(
        &self,
        descriptor: &wechat_protocol::media::TpMediaDescriptor,
        progress: media::Progress<'_>,
        sink: &mut (dyn std::io::Write + Send),
    ) -> Result<wechat_protocol::media::DownloadReceipt> {
        require_native(self.kind())?;
        let http = public_media_http(self)?;
        block_on(wechat_protocol::media::fetch_tp_media_to_async(
            descriptor,
            &*http,
            &*media_clock(self),
            progress,
            &mut media::WriteSink(sink),
        ))
    }
    /// Resolve a Channels post's playback material without downloading the
    /// video bytes. Each authenticated step is submitted once; `checkpoint`
    /// runs between steps and stops when the account is no longer current.
    fn resolve_channels_media(
        &self,
        _state: &mut AccountState,
        _post: &wechat_protocol::ChannelsPost,
        _checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<wechat_protocol::ChannelsMedia> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
    /// Resolve a Channels post's playback material, reusing and updating an
    /// ephemeral in-memory [`wechat_protocol::ChannelsTicket`] when valid.
    /// Returns `(media, ticket_refreshed)` where `ticket_refreshed` is `true`
    /// only when a fresh ticket was minted during this call.
    fn resolve_channels_media_with_ticket(
        &self,
        state: &mut AccountState,
        post: &wechat_protocol::ChannelsPost,
        _cached_ticket: &mut Option<wechat_protocol::ChannelsTicket>,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<(wechat_protocol::ChannelsMedia, bool)> {
        self.resolve_channels_media(state, post, checkpoint)
            .map(|media| (media, false))
    }
    fn push_connection(&self, _state: &AccountState) -> Result<Box<dyn PushConnection>> {
        bail!(
            "{}",
            if self.kind() == UpstreamKind::Simulator {
                "unsupported_simulator_operation"
            } else {
                "account_runtime_required"
            }
        )
    }
}

/// The network: login clients, account owners and CDN transfers share one
/// native async transport (Tokio streams and a pooled HTTP/1.1 client);
/// message media URLs use a separate public-address-only HTTP client.
pub(crate) struct NativeUpstream {
    transport: ProtocolTransport,
    public_http: Arc<dyn HttpTransport>,
}
impl NativeUpstream {
    pub(crate) fn new() -> Result<Self> {
        let mut transport = ProtocolTransport::native()?;
        // Detached account exchanges always run on the runtime that owns the
        // shared connection pool, even when a synchronous caller (a call
        // worker thread, a test) waits on a temporary runtime.
        if let Ok(spawner) = wechat_protocol::transport::TokioSpawner::current() {
            transport = transport.with_spawner(std::sync::Arc::new(spawner));
        }
        let upstream = Self {
            transport,
            public_http: Arc::new(NativeHttpTransport::new(DestinationPolicy::PublicOnly)?),
        };
        #[cfg(test)]
        let upstream = upstream.refusing_connections();
        Ok(upstream)
    }

    /// The same client without a network. See `test_network_guard`.
    #[cfg(test)]
    fn refusing_connections(mut self) -> Self {
        let (streams, http) = crate::test_network_guard::refused();
        self.transport.streams = streams;
        self.transport.http = http.clone();
        self.public_http = http;
        self
    }
}
impl Upstream for NativeUpstream {
    fn uses_account_owner(&self) -> bool {
        true
    }
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn native(&self, options: NativeOptions) -> Result<NativeClient> {
        NativeClient::with_transport(options, self.transport.clone())
    }
    fn protocol_transport(&self) -> Option<ProtocolTransport> {
        Some(self.transport.clone())
    }
    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(self.public_http.clone())
    }
}

/// The clock media downloads check expiry against: the protocol transport's,
/// or the system clock for upstreams without one.
pub(crate) fn media_clock<U: Upstream + ?Sized>(
    upstream: &U,
) -> Arc<dyn wechat_protocol::transport::Clock> {
    match upstream.protocol_transport() {
        Some(transport) => transport.clock,
        None => Arc::new(SystemClock::new()),
    }
}

/// The upstream's public-address-only media HTTP transport.
pub(crate) fn public_media_http<U: Upstream + ?Sized>(
    upstream: &U,
) -> Result<Arc<dyn HttpTransport>> {
    upstream
        .public_media_http()
        .context("Native media downloads need the upstream's public HTTP transport")
}

struct NativeChallenge {
    client: NativeClient,
    attempt: LoginAttempt,
}
impl LoginChallenge for NativeChallenge {
    fn qr_png(&self) -> &[u8] {
        &self.attempt.qr_png
    }
    fn expires_at(&self) -> u32 {
        self.attempt.expires_at
    }
    fn lan_login_state(&self) -> Option<&'static str> {
        self.attempt.lan_login_state()
    }
    fn poll(
        &mut self,
        deadline: Instant,
        cancelled: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Result<LoginStatus> {
        block_on(
            self.client
                .poll_login_guarded_async(&mut self.attempt, deadline, cancelled),
        )
    }
    fn complete(&mut self) -> Result<AccountState> {
        block_on(self.client.complete_login_async(&mut self.attempt))
    }
    fn refresh(&self) -> Result<Box<dyn LoginChallenge>> {
        // The attempt carries its own hosts; the transport is the shared one.
        let client = self.client.clone();
        let attempt = block_on(client.refresh_qr_login_async(&self.attempt))?;
        Ok(Box::new(Self { client, attempt }))
    }
}

pub(crate) fn validate_store(store: &wechat_store::Store, kind: UpstreamKind) -> Result<()> {
    let marker = store.root.join(SIMULATOR_MARKER);
    match kind {
        UpstreamKind::Native => ensure!(
            !marker.try_exists()?,
            codes::SIMULATOR_STORE_REQUIRES_DEV_RUNTIME
        ),
        UpstreamKind::Simulator => {
            let metadata = std::fs::symlink_metadata(&marker)?;
            ensure!(
                metadata.is_file()
                    && !wechat_platform::is_link(&metadata)
                    && metadata.len() == SIMULATOR_MARKER_CONTENT.len() as u64
                    && std::fs::read_to_string(marker)? == SIMULATOR_MARKER_CONTENT,
                codes::SIMULATOR_REQUIRES_ISOLATED_STORE
            );
            let root = std::fs::canonicalize(&store.root)?;
            for account in store.accounts()? {
                ensure!(
                    account.storage_mode == "managed",
                    codes::SIMULATOR_REQUIRES_MANAGED_PROFILES
                );
                ensure!(
                    std::fs::canonicalize(&account.profile_path)?.starts_with(&root),
                    codes::SIMULATOR_REQUIRES_ISOLATED_PROFILES
                );
            }
        }
    }
    Ok(())
}

/// The code an operation the upstream does not carry fails with.
fn unavailable(kind: UpstreamKind) -> wechat_error::ErrorCode {
    if kind == UpstreamKind::Simulator {
        codes::UNSUPPORTED_SIMULATOR_OPERATION
    } else {
        codes::ACCOUNT_RUNTIME_REQUIRED
    }
}

/// Refuse a Moments request the upstream does not answer, before anything is
/// written or sent.
pub(crate) fn require_moments(upstream: &dyn Upstream) -> Result<()> {
    ensure!(upstream.answers_moments(), unavailable(upstream.kind()));
    Ok(())
}

pub(crate) fn require_native(kind: UpstreamKind) -> Result<()> {
    ensure!(
        kind == UpstreamKind::Native,
        codes::UNSUPPORTED_SIMULATOR_OPERATION
    );
    Ok(())
}

pub(crate) fn validate_profile_path(root: &Path, profile: &Path) -> Result<()> {
    ensure!(
        std::fs::canonicalize(profile)?.starts_with(std::fs::canonicalize(root)?),
        codes::SIMULATOR_REQUIRES_ISOLATED_PROFILES
    );
    Ok(())
}
