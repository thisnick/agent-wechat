use serde::{Deserialize, Serialize};
use wechat_protocol::{AccountState, DeviceProfile, LoginStatus};

pub const HOST: &str = "simulation.invalid.wechat.com";
pub const MAX_BODY: usize = 1024 * 1024;
pub const MAX_MEDIA_BODY: usize = 36 * 1024 * 1024;

/// Prefix of the address of a synthetic contact's remark image, followed by
/// its username.
pub(crate) const REMARK_IMAGE_ADDRESS: &str = "agentwechat-simulator://remark-image/";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub account: String,
    pub generation: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    StartLogin {
        account: String,
        device: DeviceProfile,
        computer_name: String,
        saved: bool,
    },
    PollLogin {
        challenge: String,
    },
    CompleteLogin {
        challenge: String,
    },
    RefreshLogin {
        challenge: String,
    },
    Logout {
        session: Session,
    },
    Heartbeat {
        session: Session,
        cursor: Vec<u8>,
    },
    Sync {
        session: Session,
        cursor: Vec<u8>,
    },
    SendText {
        session: Session,
        destination: String,
        content: String,
        created_at: u32,
        client_id: u32,
    },
    SendTextWithSource {
        session: Session,
        destination: String,
        content: String,
        created_at: u32,
        client_id: u32,
        source: String,
    },
    SendQuote {
        session: Session,
        destination: String,
        content: String,
        created_at: u32,
        client_id: u32,
        #[serde(default)]
        source: Option<String>,
    },
    SendContactCard {
        session: Session,
        destination: String,
        content: String,
        msg_type: u32,
        created_at: u32,
        client_id: u32,
    },
    SendLocation {
        session: Session,
        destination: String,
        content: String,
        created_at: u32,
        client_id: u32,
    },
    SendAppMsg {
        session: Session,
        destination: String,
        client_id: String,
        created_at: u32,
        subtype: u32,
        content: String,
    },
    /// Pat a member of a chat. The reply carries the filled-in pat system
    /// message; like the real service, nothing is echoed to the sender.
    SendPat {
        session: Session,
        chat: String,
        patted: String,
        client_id: String,
    },
    /// Inspect, open or query details of a synthetic ordinary red packet.
    RedPacket {
        session: Session,
        request: RedPacketRpc,
    },
    Poll {
        session: Session,
        after: u64,
    },
    Media {
        session: Session,
        request: MediaRequest,
    },
    Read {
        session: Session,
        notification: wechat_protocol::SessionReadNotification,
    },
    /// Cross-device conversation mark that names no message (`statusnotify`,
    /// opcode 1 or 13).
    SessionMark {
        session: Session,
        notification: wechat_protocol::SessionMarkNotification,
    },
    /// Cross-device Moments notice read notification (`statusnotify`, opcode 7).
    MomentNoticesRead {
        session: Session,
        notification: wechat_protocol::MomentNoticesReadNotification,
    },
    Contacts {
        session: Session,
        ids: Vec<String>,
    },
    /// Exact lookup of a synthetic WeCom (`@openim`) contact (CGI 881).
    OpenImContact {
        session: Session,
        username: String,
    },
    Avatar {
        session: Session,
        username: String,
    },
    ContactRemarkImage {
        session: Session,
        username: String,
    },
    GroupMutation {
        session: Session,
        request: wechat_protocol::GroupRpc,
    },
    ContactMutation {
        session: Session,
        request: wechat_protocol::ContactRpc,
    },
    RawRpc {
        session: Session,
        cgi: u16,
        path: String,
        body: Vec<u8>,
    },
    GroupDetail {
        session: Session,
        room: String,
    },
    GroupPinChange {
        session: Session,
        room: String,
        change: wechat_protocol::GroupPinChange,
    },
    GroupQrCode {
        session: Session,
        room: String,
    },
    OwnProfile {
        session: Session,
    },
    OwnProfileOplog {
        session: Session,
        ops: Vec<wechat_protocol::own_profile::OwnProfileOplog>,
    },
    UploadOwnAvatar {
        session: Session,
        jpeg_bytes: Vec<u8>,
    },
    OwnQrCode {
        session: Session,
        style: wechat_protocol::own_profile::OwnQrCodeStyle,
        reset: bool,
    },
    DownloadOwnCover {
        session: Session,
    },
    UploadOwnCover {
        session: Session,
        cover_bytes: Vec<u8>,
    },
    TextStatusIcons {
        session: Session,
    },
    TextStatusHistories {
        session: Session,
        limit: u32,
    },
    PublishTextStatus {
        session: Session,
        input: wechat_protocol::text_status::PublishTextStatusInput,
    },
    ClearTextStatus {
        session: Session,
        status_id: String,
    },
    Room {
        session: Session,
        room: String,
    },
    /// A Moments request. The reply is the raw response the native client
    /// decodes.
    Moments {
        session: Session,
        request: MomentsRpc,
    },
    /// A Favorites request (storage usage, sync streams, details, adds and edits).
    Favorites {
        session: Session,
        request: FavoritesRpc,
    },
    /// Sync synthetic 1:1 personal contact typing tickets (CGI 17849).
    SyncTypingTickets {
        session: Session,
        synckey: u64,
        scene: u32,
    },
    /// Send a synthetic typing or voice-recording status update (cmdId 636).
    SendTyping {
        session: Session,
        receiver: String,
        status: wechat_protocol::typing::TypingStatus,
    },
    /// Refresh an Official Account's public attributes (`bizattrsync`, CGI 1075).
    SyncOfficialAccountAttributes {
        session: Session,
        username: String,
        last_attr_version: Vec<u8>,
    },
    /// Query read-only subscribe-message settings for an Official Account (`subscribemsg`, CGI 2920).
    OfficialAccountNotices {
        session: Session,
        username: String,
        action: wechat_protocol::official_accounts::SubscribeMsgReadAction,
    },
}
impl Request {
    /// The request's `op` tag, for counting what the hub asked for.
    pub fn op(&self) -> &'static str {
        match self {
            Self::StartLogin { .. } => "start_login",
            Self::PollLogin { .. } => "poll_login",
            Self::CompleteLogin { .. } => "complete_login",
            Self::RefreshLogin { .. } => "refresh_login",
            Self::Logout { .. } => "logout",
            Self::Heartbeat { .. } => "heartbeat",
            Self::Sync { .. } => "sync",
            Self::SendText { .. } => "send_text",
            Self::SendTextWithSource { .. } => "send_text_with_source",
            Self::SendQuote { .. } => "send_quote",
            Self::SendContactCard { .. } => "send_contact_card",
            Self::SendLocation { .. } => "send_location",
            Self::SendAppMsg { .. } => "send_app_msg",
            Self::SendPat { .. } => "send_pat",
            Self::RedPacket { .. } => "red_packet",
            Self::Poll { .. } => "poll",
            Self::Media { .. } => "media",
            Self::Read { .. } => "read",
            Self::SessionMark { .. } => "session_mark",
            Self::MomentNoticesRead { .. } => "moment_notices_read",
            Self::Contacts { .. } => "contacts",
            Self::OpenImContact { .. } => "openim_contact",
            Self::Avatar { .. } => "avatar",
            Self::ContactRemarkImage { .. } => "contact_remark_image",
            Self::GroupMutation { .. } => "group_mutation",
            Self::ContactMutation { .. } => "contact_mutation",
            Self::RawRpc { .. } => "raw_rpc",
            Self::GroupDetail { .. } => "group_detail",
            Self::GroupPinChange { .. } => "group_pin_change",
            Self::GroupQrCode { .. } => "group_qr_code",
            Self::OwnProfile { .. } => "own_profile",
            Self::OwnProfileOplog { .. } => "own_profile_oplog",
            Self::UploadOwnAvatar { .. } => "upload_own_avatar",
            Self::OwnQrCode { .. } => "own_qr_code",
            Self::DownloadOwnCover { .. } => "download_own_cover",
            Self::UploadOwnCover { .. } => "upload_own_cover",
            Self::TextStatusIcons { .. } => "text_status_icons",
            Self::TextStatusHistories { .. } => "text_status_histories",
            Self::PublishTextStatus { .. } => "publish_text_status",
            Self::ClearTextStatus { .. } => "clear_text_status",
            Self::Room { .. } => "room",
            Self::Moments { request, .. } => request.op(),
            Self::Favorites { request, .. } => request.op(),
            Self::SyncTypingTickets { .. } => "sync_typing_tickets",
            Self::SendTyping { .. } => "send_typing",
            Self::SyncOfficialAccountAttributes { .. } => "sync_official_account_attributes",
            Self::OfficialAccountNotices { .. } => "official_account_notices",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum MediaRequest {
    Upload {
        metadata: wechat_protocol::media::UploadedMedia,
        encrypted: String,
    },
    Download {
        descriptor: wechat_protocol::media::MediaDescriptor,
    },
    Sticker {
        descriptor: wechat_protocol::media::StickerDescriptor,
    },
    Submit {
        destination: String,
        client_id: String,
        created_at: u32,
        message_type: u32,
        content: String,
        voice: Option<String>,
    },
    Voice {
        server_id: u64,
        length: u32,
        offset: u32,
    },
}

/// A Moments request, by the CGI it stands for.
#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum MomentsRpc {
    /// A Moments sync (CGI 214) with the account's sync key.
    Sync { key: Vec<u8> },
    /// One post (CGI 210).
    Post { id: u64 },
    /// A like, or with `text` a comment (CGI 213).
    Comment {
        id: u64,
        client_id: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        reply_comment_id: Option<i32>,
        #[serde(default)]
        reply_username: Option<String>,
    },
    /// An unlike, or with `comment` deleting the comment with that 32-bit ID
    /// (CGI 218).
    ObjectOp {
        id: u64,
        #[serde(default)]
        comment: Option<i32>,
    },
    /// Publish the post XML (`ObjectDesc`) the hub built, created at
    /// `create_time` (CGI 209). A repeated client ID returns the post it
    /// published.
    Publish {
        client_id: String,
        create_time: u32,
        xml: String,
    },
    /// Pin this account's own post, or take its pin away (CGI 11969).
    Pin { id: u64, pinned: bool },
    /// The posts a person pinned (CGI 7678), in one page.
    PinnedPosts { username: String },
    /// Delete this account's own post (CGI 218); deleting a post that is
    /// gone is harmless, as on WeChat.
    DeletePost { id: u64 },
    /// A feed page (CGI 211): posts older than `max_id`, or the newest when it
    /// is 0.
    Feed { max_id: u64 },
    /// One person's album page (CGI 212), in the same way.
    Album { username: String, max_id: u64 },
    /// Synthetic photo, video or thumbnail bytes for a seeded Moments post.
    Media {
        url: String,
        thumb: bool,
        video: bool,
    },
}
impl MomentsRpc {
    /// The request's name, for counting what the hub asked for.
    pub fn op(&self) -> &'static str {
        match self {
            Self::Sync { .. } => "moments_sync",
            Self::Post { .. } => "moments_post",
            Self::Comment { text: None, .. } => "moments_like",
            Self::Comment { .. } => "moments_comment",
            Self::ObjectOp { comment: None, .. } => "moments_unlike",
            Self::ObjectOp { .. } => "moments_delete_comment",
            Self::Publish { .. } => "moments_publish",
            Self::Pin { .. } => "moments_pin",
            Self::PinnedPosts { .. } => "moments_pinned",
            Self::DeletePost { .. } => "moments_delete",
            Self::Feed { .. } => "moments_feed",
            Self::Album { .. } => "moments_album",
            Self::Media { .. } => "moments_media",
        }
    }
}

/// A Favorites request, by the CGI it stands for.
#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum FavoritesRpc {
    /// Storage usage and note upload config (CGI 438).
    Info,
    /// One page of the item or tag sync stream (CGI 400).
    SyncPage {
        selector: wechat_protocol::favorites::FavoriteSyncSelector,
        key: Vec<u8>,
        scene: wechat_protocol::favorites::FavoriteSyncScene,
    },
    /// Item details by ID (CGI 402).
    BatchGet { ids: Vec<u32> },
    /// Delete items by ID (CGI 403).
    Delete { ids: Vec<u32> },
    /// Add or remove tags on items (CGI 6983).
    BindTags {
        bindings: Vec<wechat_protocol::favorites::FavoriteTagBinding>,
    },
    /// Rename tags by ID (CGI 6926).
    RenameTags {
        renames: Vec<wechat_protocol::favorites::FavoriteTagRename>,
    },
    /// Delete tags by ID (CGI 6919).
    DeleteTags { ids: Vec<u32> },
    /// Star an item or take its star away (CGI 14387).
    Star { id: u32, starred: bool },
    /// Add a favorite item (CGI 401).
    Add {
        request: wechat_protocol::favorites::FavoriteAddRequest,
    },
    /// Fast-upload check for Favorites files (CGI 8756).
    CheckFastUpload {
        checks: Vec<wechat_protocol::favorites::FavoriteFastUploadCheck>,
    },
    /// Upload an encrypted Favorites file to synthetic CDN storage.
    Upload {
        file_type: wechat_protocol::favorites::FavoriteFileType,
        file_key: String,
        aes_key_hex: String,
        digest: wechat_protocol::favorites::FavoriteFileDigest,
    },
    /// Download a Favorites CDN object from synthetic storage.
    Download {
        descriptor: wechat_protocol::favorites::FavoriteDownloadDescriptor,
    },
    /// Move an existing favorite's update time (CGI 426).
    Touch { id: u32, update_time: u32 },
    /// Replace a favorite's whole XML (CGI 426 replace-object, note edit).
    Edit { id: u32, xml: String },
}
impl FavoritesRpc {
    /// The request's name, for counting what the hub asked for.
    pub fn op(&self) -> &'static str {
        match self {
            Self::Info => "favorites_info",
            Self::SyncPage { .. } => "favorites_sync",
            Self::BatchGet { .. } => "favorites_batch_get",
            Self::Delete { .. } => "favorites_delete",
            Self::BindTags { .. } => "favorites_bind_tags",
            Self::RenameTags { .. } => "favorites_rename_tags",
            Self::DeleteTags { .. } => "favorites_delete_tags",
            Self::Star { .. } => "favorites_star",
            Self::Add { .. } => "favorites_add",
            Self::CheckFastUpload { .. } => "favorites_check_fast_upload",
            Self::Upload { .. } => "favorites_upload",
            Self::Download { .. } => "favorites_download",
            Self::Touch { .. } => "favorites_touch",
            Self::Edit { .. } => "favorites_edit",
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Challenge {
    pub id: String,
    pub qr_png: Vec<u8>,
    pub expires_at: u32,
    pub status: LoginStatus,
}

#[derive(Serialize, Deserialize)]
pub struct Authorization {
    pub state: AccountState,
}

#[derive(Serialize, Deserialize)]
pub struct SendReply {
    pub accepted: bool,
    pub server_id: Option<String>,
    /// WeChat-style result code when refused (`0` when accepted; `-1` when omitted on a refusal).
    #[serde(default)]
    pub service_code: i32,
}

/// Parameters for [`Control::GroupNotice`].
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupNoticeControl {
    pub account: String,
    pub room: String,
    pub template_type: String,
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub pc_plain: Option<String>,
    #[serde(default)]
    pub links_xml: Option<String>,
    #[serde(default = "yes")]
    pub notify: bool,
}

/// Reply to [`Request::SendPat`].
#[derive(Serialize, Deserialize)]
pub struct PatReply {
    pub accepted: bool,
    pub server_id: Option<String>,
    /// The `<sysmsg type="pat">` the service fills in for the sender.
    pub sysmsg: String,
    /// WeChat-style result code when refused (`0` when accepted; `-1` when omitted on a refusal).
    #[serde(default)]
    pub service_code: i32,
}

/// Red packet simulator RPCs (`receivewxhb`, `openwxhb`, `qrydetailwxhb`).
#[derive(Serialize, Deserialize)]
pub enum RedPacketRpc {
    Receive(wechat_protocol::red_packets::RedPacketRef),
    Open(wechat_protocol::red_packets::RedPacketOpenRequest),
    Detail(wechat_protocol::red_packets::RedPacketDetailRequest),
}

#[derive(Serialize, Deserialize)]
pub struct PollReply {
    pub sequence: u64,
    pub notified: bool,
    /// A Moments notice is waiting. A poll takes it, so it is delivered once,
    /// as a push notice is.
    #[serde(default)]
    pub moments: bool,
    /// A WeCom (OpenIM) sync notice (selector 0x20_0000) is waiting.
    #[serde(default)]
    pub openim: bool,
    /// A Favorites notice (push command 192) is waiting.
    #[serde(default)]
    pub favorites: bool,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SendFault {
    #[default]
    None,
    Reject,
    LostAcknowledgment,
}

/// Error code the scenario service returns for a refused saved-device sign-in.
/// Its response also carries the refusal's `serviceCode`.
pub const SAVED_LOGIN_REFUSED: &str = "saved_device_login_refused";

/// The scenario refused a saved-device sign-in with this service code, as
/// set by [`Control::SavedLoginFault`]. The adapter turns it back into the
/// typed saved-device refusal the native client reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedLoginRefused(pub i32);

impl std::fmt::Display for SavedLoginRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(SAVED_LOGIN_REFUSED)
    }
}

impl std::error::Error for SavedLoginRefused {}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GroupFault {
    None,
    Reject,
    PartialMembers,
    LostAcknowledgment,
}

/// Metadata lookups that [`Control::MetadataFault`] can fail.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MetadataKind {
    Contacts,
    Room,
    GroupDetail,
}
impl MetadataKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Contacts => "contacts",
            Self::Room => "room",
            Self::GroupDetail => "group_detail",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Control {
    Login {
        account: String,
        status: LoginStatus,
    },
    Advance {
        seconds: u32,
    },
    Inbound {
        account: String,
        peer: String,
        body: String,
        #[serde(default)]
        self_sent: bool,
        #[serde(default = "yes")]
        notify: bool,
        /// The contact speaking in a group conversation. Required when `peer` is a
        /// joined group and refused otherwise; groups carry no sender of their own.
        #[serde(default)]
        sender: Option<String>,
        /// Optional server ID of an earlier text message in the same conversation that
        /// this message quotes (type 49 / subtype 57 `<refermsg>`).
        #[serde(default)]
        reply_to: Option<String>,
        /// Optional partial-text excerpt selection within the quoted message (`<partialtext>`).
        /// Requires `reply_to`.
        #[serde(default)]
        partial: Option<InboundQuotePartial>,
    },
    GroupFault {
        account: String,
        fault: GroupFault,
    },
    /// Another member changed a joined group. Its name or announcement is
    /// updated, its member and detail versions advance, and the group's contact
    /// record is delivered through sync, so the hub refreshes it.
    GroupChange {
        account: String,
        room: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        announcement: Option<String>,
    },
    /// Seed synthetic joined groups with versioned contact records in the
    /// account's sync stream so the hub must fetch their member lists after
    /// login.
    SeedGroups {
        account: String,
        count: u32,
    },
    /// Queue `messages` of mixed kinds, `spacing` seconds apart, as if they had
    /// arrived while the hub was away, with one notice at the end. The reply
    /// lists each chat's server IDs in order.
    Backlog {
        account: String,
        /// Joined groups that also get messages.
        #[serde(default)]
        rooms: Vec<String>,
        messages: u32,
        #[serde(default = "one")]
        spacing: u32,
    },
    /// Add the account to a group of `members` other people, named
    /// `sim_member_0001` and up. The reply names the `room`.
    LargeGroup {
        account: String,
        members: u32,
    },
    /// Other people, named `sim_member_…` or `wxid_…`, join or leave a joined
    /// group.
    GroupMembers {
        account: String,
        room: String,
        #[serde(default)]
        add: Vec<String>,
        #[serde(default)]
        remove: Vec<String>,
    },
    /// Seed a synthetic WeCom (`@openim`) friend (`sim_wecom@openim`) with
    /// company wording and custom profile fields via OpenIM sync (CGI 810).
    SeedWecom {
        account: String,
    },
    /// Seed two synthetic followed Official Accounts (`gh_sim_harbour` and
    /// `gh_sim_transit`) along with a multi-article push and a template card.
    SeedOfficialAccounts {
        account: String,
    },
    /// Seed a synthetic WeChat ClawBot chat (`sim_clawbot@weclaw`) with an
    /// outgoing message and an incoming type-49/subtype-1 text reply.
    SeedClawbot {
        account: String,
    },
    /// The account's next `count` valid lookups of one metadata kind, for any
    /// group or contact, fail as if the network dropped them. `count` 0 clears
    /// the fault. The state reports what remains.
    MetadataFault {
        account: String,
        kind: MetadataKind,
        count: u32,
    },
    SendFault {
        account: String,
        fault: SendFault,
        /// Optional non-zero service code returned when `fault` is `reject` (defaults to `-1`).
        #[serde(default)]
        service_code: Option<i32>,
    },
    /// Deliver a group-named `sysmsgtemplate` system notice (`room@chatroom:\n<sysmsg ...>`)
    /// into a joined group's sync stream.
    GroupNotice(GroupNoticeControl),
    /// Refuses the account's saved-device sign-ins with `code` until cleared
    /// with `null`. QR sign-ins are unaffected.
    SavedLoginFault {
        account: String,
        code: Option<i32>,
    },
    Revoke {
        account: String,
    },
    Notify {
        account: String,
        #[serde(default = "one")]
        count: u32,
    },
    UnknownSync {
        account: String,
    },
    EchoSend {
        account: String,
        client_id: u32,
    },
    StatusNotification {
        account: String,
        operation_id: u32,
    },
    AdvertiseImage {
        account: String,
        peer: String,
    },
    ReceiveMedia {
        account: String,
        peer: String,
        kind: String,
        /// The contact sending into a group conversation, as for `Inbound`.
        #[serde(default)]
        sender: Option<String>,
        /// Optional server ID of an earlier message this photo, voice, video or sticker replies to.
        #[serde(default)]
        reply_to: Option<String>,
        /// Deliver as a phone-originated outgoing message from this account.
        #[serde(default)]
        self_sent: bool,
    },
    /// Deliver a group of photos and videos sharing one `<extcommoninfo><groupinfo>`
    /// so the hub projects them together as one media set.
    ReceiveMediaGroup {
        account: String,
        peer: String,
        items: Vec<MediaGroupSeedItem>,
        /// The contact sending into a group conversation, as for `Inbound`.
        #[serde(default)]
        sender: Option<String>,
        /// Optional explicit group ID; defaults to a deterministic synthetic v4 UUID.
        #[serde(default)]
        group_id: Option<String>,
        /// Optional `<count>` value; defaults to `items.len()`.
        #[serde(default)]
        count: Option<u32>,
        #[serde(default)]
        self_sent: bool,
        /// Optional server ID of an earlier message the first item replies to.
        #[serde(default)]
        reply_to: Option<String>,
    },
    /// Deliver an incoming recall control (`<sysmsg type="revokemsg">`) targeting `server_id`.
    RecallMessage {
        account: String,
        peer: String,
        server_id: String,
        #[serde(default)]
        replacement_text: Option<String>,
        /// The contact recalling in a group conversation, as for `Inbound`.
        #[serde(default)]
        sender: Option<String>,
    },
    /// Someone pats a member of a chat. It arrives as the type-10002 pat
    /// system message the service sends, with a group's `sender:` prefix.
    Pat {
        account: String,
        peer: String,
        /// Who pats: the contact in a direct chat (the default); required in a
        /// joined group.
        #[serde(default)]
        sender: Option<String>,
        /// Who is patted. Defaults to the account.
        #[serde(default)]
        patted: Option<String>,
    },
    /// A contact, or the account from another device when `author` is
    /// absent, publishes a Moments post. It reaches the account as a
    /// Moments sync object. The reply carries the post's decimal `id`.
    MomentPost {
        account: String,
        #[serde(default)]
        author: Option<String>,
        #[serde(default)]
        text: String,
        /// Raise a Moments notice (push selector 0x100) now.
        #[serde(default = "yes")]
        notify: bool,
        #[serde(default)]
        location: Option<Box<MomentSeedLocation>>,
        #[serde(default)]
        media: Vec<MomentSeedMedia>,
        #[serde(default)]
        share: Option<Box<MomentSeedShare>>,
        #[serde(default)]
        content_style: Option<u32>,
    },
    /// Set or clear the album visibility footer (`ret_tips`) returned on the
    /// final page of `author`'s album (code 2003).
    MomentAlbumNotice {
        account: String,
        author: String,
        #[serde(default)]
        notice: Option<String>,
    },
    /// A contact likes or comments on a post, or deletes one of their own
    /// comments. It reaches the account as a Moments action group; a comment's
    /// reply carries its `commentId`.
    MomentAction {
        account: String,
        /// The post's decimal ID.
        post: String,
        from: String,
        kind: MomentActionKind,
        #[serde(default)]
        text: Option<String>,
        /// The comment to delete, as `commentId` named it.
        #[serde(default)]
        comment: Option<i32>,
        /// The comment ID this comment replies to.
        #[serde(default)]
        reply_to: Option<i32>,
        /// Synthetic photo count on a seeded comment.
        #[serde(default)]
        image_count: u32,
        /// Synthetic sticker count on a seeded comment.
        #[serde(default)]
        sticker_count: u32,
        #[serde(default = "yes")]
        notify: bool,
    },
    /// Another device of this account marked a chat unread. Delivered as
    /// incoming `AddMsg` type 51 (`StatusNotify` opcode 13).
    ThreadUnread {
        account: String,
        /// The chat's username.
        peer: String,
        #[serde(default = "yes")]
        notify: bool,
    },
    /// Another device of this account opened a chat and left it, which reads
    /// it. Delivered as incoming `AddMsg` type 51 (`StatusNotify` opcodes 2 and
    /// 5).
    ThreadRead {
        account: String,
        /// The chat's username.
        peer: String,
        #[serde(default = "yes")]
        notify: bool,
    },
    /// Another device of this account marked Moments notices read. Delivered
    /// as incoming `AddMsg` type 51 (`StatusNotify` opcode 7,
    /// `MomentsUnreadMsgStatus`).
    MomentNoticesRead {
        account: String,
        /// Cutoff in Unix seconds (`<arg>`), or omitted/0 to clear all unread notices.
        #[serde(default)]
        up_to: Option<u32>,
        #[serde(default = "yes")]
        notify: bool,
    },
    /// Another device of this account marked the Moments feed indicator read.
    /// Delivered as incoming `AddMsg` type 51 (`StatusNotify` opcode 9,
    /// `MomentsTimelineStatus`).
    MomentFeedRead {
        account: String,
        /// Cutoff in Unix seconds (`<arg>`), or omitted/0 to use the message clock.
        #[serde(default)]
        up_to: Option<u32>,
        #[serde(default = "yes")]
        notify: bool,
    },
    /// Seed realistic synthetic Favorites items (note, chat history, link,
    /// photo, file, location), tags and storage usage for an account. When
    /// `include_media` is true, also attaches downloadable synthetic CDN blobs
    /// for image, video, file and rich-note items.
    SeedFavorites {
        account: String,
        #[serde(default = "yes")]
        notify: bool,
        #[serde(default)]
        include_media: bool,
    },
    /// Configure one scripted simulator response for `Request::RawRpc` on `(account, cgi, path)`.
    RawRpcRule {
        account: String,
        cgi: u16,
        path: String,
        behavior: RawRpcSimBehavior,
    },
    /// Inject a raw NewSync command directly into an account's sync queue.
    RawSyncCommand {
        account: String,
        command_id: i32,
        payload: Vec<u8>,
        #[serde(default = "yes")]
        notify: bool,
    },
    /// Inject an incoming AddMsg with caller-chosen message_type and raw content/source XML.
    RawInboundMessage {
        account: String,
        peer: String,
        message_type: i32,
        content: Vec<u8>,
        #[serde(default)]
        source: Option<String>,
        #[serde(default = "yes")]
        notify: bool,
    },
}

/// Scripted simulator response for [`Control::RawRpcRule`].
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RawRpcSimBehavior {
    /// Return `body` bytes, optionally rotating the session cookie generation.
    Reply {
        body: Vec<u8>,
        #[serde(default)]
        update_cookie: bool,
    },
    /// Fail the outer authenticated envelope with WeChat service code `code`.
    EnvelopeRejected { code: i32 },
    /// Accept the request on the wire and drop the reply to test uncertain handling.
    DropAfterSubmit,
    /// Accept a caller sign-out RPC and revoke the server session (also refusing renewal).
    SignOutSession,
}

/// Wire reply returned by `Engine` for `Request::RawRpc`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RawRpcSimResponse {
    pub body: Vec<u8>,
    pub cookie_updated: bool,
    #[serde(default)]
    pub envelope_error: Option<i32>,
    #[serde(default)]
    pub drop_after_submit: bool,
}

/// Partial-text excerpt selection for [`Control::Inbound`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InboundQuotePartial {
    /// Exact substring of the quoted message to quote.
    pub text: String,
    /// Optional zero-based occurrence index when `text` appears more than once.
    #[serde(default)]
    pub occurrence: Option<u32>,
}

/// One photo or video item for [`Control::ReceiveMediaGroup`].
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaGroupSeedItem {
    /// `"image"` or `"video"`.
    pub kind: String,
    /// Optional named synthetic illustration (`sunset`, `forest`, `coffee`, `bench`, `harbor`, `editorial`, `autumn`, `live`).
    #[serde(default)]
    pub art: Option<String>,
}

/// Optional place metadata for [`Control::MomentPost`].
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MomentSeedLocation {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
}

/// One synthetic photo or video item for [`Control::MomentPost`].
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MomentSeedMedia {
    /// `"image"` or `"video"`.
    pub kind: String,
    /// Named synthetic illustration (`sunset`, `forest`, `coffee`, `bench`, `harbor`, `editorial`, `autumn`, `live`).
    #[serde(default)]
    pub art: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub duration_seconds: Option<u32>,
}

/// Optional shared card for [`Control::MomentPost`].
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MomentSeedShare {
    /// One of the `MomentShareKind` wire names.
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub cover_art: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub item_id: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub duration_seconds: Option<u32>,
    #[serde(default)]
    pub playable: Option<bool>,
    #[serde(default)]
    pub live_status: Option<String>,
}
/// What a contact does on a Moments post, as [`Control::MomentAction`] sets.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MomentActionKind {
    Like,
    Comment,
    /// Delete the contact's own comment named by `comment`.
    DeleteComment,
}

fn yes() -> bool {
    true
}
fn one() -> u32 {
    1
}
