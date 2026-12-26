//! Scoped async account requests.
//!
//! [`NativeClient::request`] begins one account exchange and hands the caller an
//! [`AsyncAccountRequest`] for a single operation. The operation's own result
//! is returned to the closure before the account update is committed, so a
//! verified reply survives a later commit failure (for example a logout fence
//! or a persistence error).
use super::*;
use crate::transport::{MaybeSend, MaybeSync};

/// One account exchange taken out of the owner: the snapshot state the
/// operation works on and the barrier that commits or discards its update.
pub(crate) struct ExchangeParts {
    pub(super) owner: Arc<OwnedAccount>,
    pub(super) exchange: Exchange,
    pub(super) state: AccountState,
    pub(super) cancellation: Arc<AtomicBool>,
    /// Whether this operation already handed bytes to transport, so a later
    /// fence cannot mark the whole operation as not submitted.
    pub(super) prior_admission: bool,
}

/// The exchange an [`AsyncAccountRequest`] lends to its operation.
pub(crate) struct RequestScope {
    inner: Mutex<ScopeInner>,
    /// Signalled whenever a lent exchange comes back (or is lost).
    returned: Notify,
}

struct ScopeInner {
    parts: Option<ExchangeParts>,
    /// An operation handed bytes to transport; no other may follow it.
    spent: bool,
    /// An operation currently holds the exchange.
    busy: bool,
    closed: bool,
    /// The request's future was dropped: whoever holds the exchange commits
    /// it instead of handing it back.
    abandoned: bool,
}

impl RequestScope {
    fn new(parts: ExchangeParts) -> Self {
        Self {
            inner: Mutex::new(ScopeInner {
                parts: Some(parts),
                spent: false,
                busy: false,
                closed: false,
                abandoned: false,
            }),
            returned: Notify::new(),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, ScopeInner>> {
        self.inner
            .lock()
            .map_err(|_| anyhow::anyhow!("Account request context unavailable"))
    }

    /// Lend the exchange to one operation. Once an operation has handed bytes
    /// to transport, another is refused without the not-submitted marker: it
    /// must not relabel the first, possibly accepted, operation.
    fn acquire(&self) -> Result<ExchangeParts> {
        let mut inner = self.lock()?;
        ensure!(
            !inner.spent && !inner.busy,
            "Account request context already consumed"
        );
        let parts = inner
            .parts
            .take()
            .context("Account request context has ended")?;
        inner.busy = true;
        Ok(parts)
    }

    /// Take the exchange back from an operation, or record that it was lost.
    /// After the request was abandoned, commit the exchange here instead so a
    /// verified cookie from the finished operation is still adopted.
    fn give_back(&self, parts: Option<ExchangeParts>) {
        let mut orphaned = None;
        if let Ok(mut inner) = self.lock() {
            inner.busy = false;
            if let Some(parts) = parts {
                inner.spent |= parts.prior_admission;
                if inner.abandoned {
                    orphaned = Some(parts);
                } else if !inner.closed {
                    inner.parts = Some(parts);
                }
            }
        }
        self.returned.notify_one();
        if let Some(parts) = orphaned {
            commit_abandoned(parts);
        }
    }

    /// The request's future was dropped before it committed. Commit an idle
    /// exchange now; an operation still running commits when it gives back.
    fn abandon(&self) {
        let parts = match self.lock() {
            Ok(mut inner) => {
                inner.abandoned = true;
                inner.closed = true;
                inner.parts.take()
            }
            Err(_) => None,
        };
        if let Some(parts) = parts {
            commit_abandoned(parts);
        }
    }

    /// Close the scope once no operation holds the exchange, returning it
    /// unless an operation lost it.
    async fn close_when_idle(&self) -> Result<Option<ExchangeParts>> {
        loop {
            {
                let mut inner = self.lock()?;
                if !inner.busy {
                    inner.closed = true;
                    return Ok(inner.parts.take());
                }
            }
            self.returned.notified().await;
        }
    }

    fn account(&self) -> Result<AccountState> {
        self.lock()?
            .parts
            .as_ref()
            .map(|parts| parts.state.clone())
            .context("Account request context is in use or has ended")
    }
}

/// Adopt whatever verified cookie an abandoned request's operations left in
/// its state, as an ordinary detached RPC would. There is no caller left to
/// report a commit failure to.
fn commit_abandoned(parts: ExchangeParts) {
    let _ = finish_account_exchange(parts.exchange, &parts.state, Ok(()));
}

/// Commits the request's exchange if its future is dropped before it
/// finishes.
struct AbandonOnDrop(Option<Arc<RequestScope>>);

impl Drop for AbandonOnDrop {
    fn drop(&mut self) {
        if let Some(scope) = self.0.take() {
            scope.abandon();
        }
    }
}

/// An exchange lent to one scoped operation. Dropping it without returning
/// the exchange (a panic, or an inline operation that was cancelled) still
/// releases the scope so the request can finish.
struct ScopeLoan {
    scope: Arc<RequestScope>,
    returned: bool,
}

impl ScopeLoan {
    fn give_back(mut self, parts: ExchangeParts) {
        self.returned = true;
        self.scope.give_back(Some(parts));
    }
}

impl Drop for ScopeLoan {
    fn drop(&mut self) {
        if !self.returned {
            self.scope.give_back(None);
        }
    }
}

impl NativeClient {
    /// Admit one exchange on this client's account owner.
    fn begin_parts(&self, cancellation: Arc<AtomicBool>) -> Result<ExchangeParts> {
        let owner = self.owned_account()?.clone();
        let (exchange, state) = owner
            .begin()
            .map_err(|error| error.context(NativeRequestNotSubmitted))?;
        Ok(ExchangeParts {
            owner,
            exchange,
            state,
            cancellation,
            prior_admission: false,
        })
    }

    /// Run one account exchange on `transport`, detached from the caller's
    /// future. Inside a scoped request it borrows that request's exchange and
    /// returns it; otherwise it begins a new exchange and commits the update
    /// after `body` returns.
    pub(super) async fn run_account_exchange<T, F, Fut>(
        &self,
        transport: &crate::transport::ProtocolTransport,
        body: F,
    ) -> Result<T>
    where
        T: MaybeSend + 'static,
        F: FnOnce(ExchangeParts) -> Fut + MaybeSend + 'static,
        Fut: Future<Output = (ExchangeParts, Result<T>)> + MaybeSend + 'static,
    {
        if let Some(scope) = &self.scope {
            let mut parts = scope.acquire()?;
            let loan = ScopeLoan {
                scope: scope.clone(),
                returned: false,
            };
            return run_detached_exchange(transport, move |cancellation| async move {
                // Cancelling this operation (or the whole request) stops it
                // before submission; afterwards it runs to completion.
                let request_cancellation = std::mem::replace(&mut parts.cancellation, cancellation);
                let (mut parts, result) = body(parts).await;
                parts.cancellation = request_cancellation;
                loan.give_back(parts);
                result
            })
            .await;
        }
        let mut parts = self.begin_parts(Arc::new(AtomicBool::new(false)))?;
        run_detached_exchange(transport, move |cancellation| async move {
            parts.cancellation = cancellation;
            let (parts, result) = body(parts).await;
            finish_account_exchange(parts.exchange, &parts.state, result)
        })
        .await
    }

    /// Execute one scoped account operation on this client's
    /// [`crate::transport::ProtocolTransport`], with the same admission,
    /// credential-generation, storage and handoff barriers as the ordinary
    /// account operations.
    ///
    /// `operation` is an async closure that receives an [`AsyncAccountRequest`]
    /// for one operation, for example
    /// `client.request(async |request| request.sync(&cursor).await)`. Whatever
    /// that operation returned is visible inside the closure before the
    /// account update is committed, so a caller can keep a verified reply even
    /// when this method then fails to commit (for example with
    /// [`AccountPersistenceFailed`] or after a logout fence). Such a failure
    /// never authorizes resubmission.
    ///
    /// The operation runs detached like the ordinary async methods: if its
    /// future is dropped after submission (for example by a timeout inside the
    /// closure), it still completes on Tokio or the configured spawner, and
    /// this method waits for it before committing. If this method's own future
    /// is dropped, the finished operation's verified cookie is still committed.
    /// Without Tokio or a spawner, the operation runs inline and must not be
    /// dropped after submission.
    ///
    /// The request holds the account's handoff barrier until the closure
    /// returns: calling `shutdown`, `quiesce_and_export` or `logout` on this
    /// account from inside the closure waits forever.
    #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
    pub async fn request<T, F>(&self, operation: F) -> Result<T>
    where
        F: AsyncFnOnce(&mut AsyncAccountRequest) -> Result<T>,
    {
        let cancellation = Arc::new(AtomicBool::new(false));
        let _cancel_on_drop = CancelOnDrop(cancellation.clone());
        let scope = Arc::new(RequestScope::new(self.begin_parts(cancellation)?));
        // The scoped handle has no account of its own, so every entry point
        // that would begin another exchange fails closed.
        let mut client = Self::with_transport(self.options.clone(), self.transport.clone())?;
        client.scope = Some(scope.clone());
        let mut abandon = AbandonOnDrop(Some(scope.clone()));
        let mut request = AsyncAccountRequest { client };
        let result = operation(&mut request).await;
        drop(request);
        let parts = scope.close_when_idle().await;
        // From here on the request commits (or reports a lost context) itself.
        abandon.0 = None;
        let parts =
            parts?.context("Account request operation ended without returning its context")?;
        finish_account_exchange(parts.exchange, &parts.state, result)
    }
}

/// A single logical operation inside [`NativeClient::request`]. It borrows the
/// request's temporary account state and is not an account owner. Only one
/// operation may hand bytes to transport through it; an operation that failed
/// before submission does not use it up.
pub struct AsyncAccountRequest {
    client: NativeClient,
}

macro_rules! scoped {
    ($(#[$meta:meta])* $name:ident($($arg:ident: $ty:ty),*) -> $result:ty) => {
        $(#[$meta])*
        pub async fn $name(&mut self, $($arg: $ty),*) -> Result<$result> {
            self.client.$name($($arg),*).await
        }
    };
}

impl AsyncAccountRequest {
    /// A copy of the request's account state for protocol preparation and
    /// journal binding. It is secret, not an independent owner or a handoff.
    /// Unavailable while an operation is running.
    pub fn account(&self) -> Result<AccountState> {
        self.client
            .scope
            .as_ref()
            .context("Account request context has ended")?
            .account()
    }

    scoped!(
        /// Read one page of the account's Moments feed.
        moments_timeline(request: &crate::moments::TimelineRequest) -> crate::moments::TimelinePage);
    scoped!(
        /// Read one page of one person's Moments album.
        moments_user_page(request: &crate::moments::UserPageRequest) -> crate::moments::UserPage);
    scoped!(
        /// Read one page of one person's Moments album with the pinned posts it carries.
        moments_user_page_with_pinned(request: &crate::moments::UserPageRequest) -> (crate::moments::UserPage, crate::moments::PinnedPage));
    scoped!(
        /// Read one Moments post; `None` when the server returns no post.
        moments_object_detail(id: u64) -> Option<crate::moments::SnsObject>);
    scoped!(
        /// Run one Moments sync with the account's sync key.
        moments_sync(key: &[u8]) -> crate::moments::SyncReply);
    scoped!(
        /// Like or comment on a Moments post, once.
        moments_comment(request: &crate::moments::CommentRequest) -> Option<crate::moments::SnsObject>);
    scoped!(
        /// Post to Moments, once.
        moments_post(request: &crate::moments::PostRequest) -> crate::moments::SnsObject);
    scoped!(
        /// Unlike a Moments post, delete one of its comments or delete this
        /// account's own post, once.
        moments_object_op(id: u64, op: crate::moments::ObjectOp) -> ());
    scoped!(
        /// Pin this account's own Moments post, or take its pin away.
        moments_pin(id: u64, pinned: bool) -> ());
    scoped!(
        /// Read one page of the posts a person pinned.
        moments_pinned(username: &str, cursor: u64) -> crate::moments::PinnedPage);
    scoped!(
        /// Read the Moments upload routes of `getcdndns`.
        moments_cdn_routes() -> crate::moments::SnsCdnRoutes);
    scoped!(
        /// Fetch one sync page.
        sync(cursor: &[u8]) -> crate::SyncBatch);
    scoped!(
        /// Fetch one sync page for `scene` (6 or 7).
        sync_scene(cursor: &[u8], scene: u32) -> crate::SyncBatch);
    scoped!(
        /// Send one heartbeat.
        heartbeat(cursor: &[u8]) -> crate::Heartbeat);
    scoped!(
        /// Discover a contact by WeChat ID; does not establish friendship.
        search_contact(query: &str) -> crate::ContactSearchResult);
    scoped!(
        /// Submit a friend request once, without profile writeback.
        send_contact_request(input: &crate::SendContactRequest) -> crate::ContactRequestReply);
    scoped!(
        /// Accept the supplied incoming request once, without profile writeback.
        accept_contact_request(input: &crate::AcceptContactRequest) -> crate::ContactRequestReply);
    scoped!(
        /// Remove this account's contact relationship once.
        remove_contact(username: &str) -> crate::GroupMutationReply);
    scoped!(
        /// Return protected authenticated contact reply bytes before interpretation.
        contact_rpc_raw(request: &crate::ContactRpc) -> Vec<u8>);
    scoped!(
        /// Look up contacts by username.
        lookup_contacts(ids: &[String]) -> crate::ContactLookup);
    scoped!(
        /// Look up contacts and return the decoded reply with its raw bytes.
        lookup_contacts_receipt(ids: &[String]) -> crate::MetadataReply<crate::ContactLookup>);
    scoped!(
        /// Look up contacts and return the raw reply bytes.
        lookup_contacts_raw(ids: &[String]) -> Vec<u8>);
    scoped!(
        /// Read one exact OpenIM contact using optional group context and a supplied ticket.
        lookup_openim_contact(username: &str, room: Option<&str>, ticket: Option<&str>) -> crate::OpenImContact);
    scoped!(
        /// Return the authenticated OpenIM reply bytes for caller-owned receipt storage.
        lookup_openim_contact_raw(username: &str, room: Option<&str>, ticket: Option<&str>) -> Vec<u8>);
    scoped!(
        /// Read one group's member roster.
        lookup_room(room: &str, version: u32) -> crate::RoomRoster);
    scoped!(
        /// Read one group's member roster with its raw reply bytes.
        lookup_room_receipt(room: &str, version: u32) -> crate::MetadataReply<crate::RoomRoster>);
    scoped!(
        /// Read one group's member roster as raw reply bytes.
        lookup_room_raw(room: &str, version: u32) -> Vec<u8>);
    scoped!(
        /// Read one contact bootstrap page.
        init_contacts(contact_sequence: u32, room_sequence: u32) -> crate::InitContactPage);
    scoped!(
        /// Read one contact bootstrap page with its raw reply bytes.
        init_contacts_receipt(contact_sequence: u32, room_sequence: u32) -> crate::MetadataReply<crate::InitContactPage>);
    scoped!(
        /// Download contact avatars by username.
        download_avatars(ids: &[String]) -> Vec<crate::AvatarBytes>);
    scoped!(
        /// Download one voice chunk.
        download_voice_chunk(server_id: u64, length: u32, offset: u32) -> crate::VoiceChunk);
    scoped!(
        /// Fetch one chunk of an oversized application-message attachment through CGI 221.
        download_app_attach_chunk(request: &crate::AppAttachRequest) -> crate::AppAttachChunk);
    scoped!(
        /// Read the account's CDN configuration.
        cdn_config() -> crate::media::CdnConfig);
    scoped!(
        /// Read the CDN configuration for one large-file route.
        large_cdn_config(route: crate::media::LargeCdnRoute) -> crate::media::CdnConfig);
    scoped!(
        /// Request a new H5 ticket for Channels post lookups. Submitted once.
        channels_ticket() -> crate::ChannelsTicket);
    scoped!(
        /// Request the authenticated page address for a Channels post. Submitted once.
        channels_page(post: &crate::ChannelsPost) -> crate::ChannelsPage);
    scoped!(
        /// Request a Channels post's detail and its single video's fresh playback material.
        channels_media(post: &crate::ChannelsPost, ticket: &crate::ChannelsTicket, page: &crate::ChannelsPage) -> crate::ChannelsMedia);
    scoped!(
        /// Read one group inventory page.
        group_inventory(cursor: &[u8]) -> crate::GroupMetadataPage);
    scoped!(
        /// Read one group's detail as raw reply bytes.
        group_detail_raw(group: &str) -> Vec<u8>);
    scoped!(
        /// Fetch one joined group's invite QR code as raw reply bytes.
        group_qr_code_raw(group: &str) -> Vec<u8>);
    scoped!(
        /// Pin one message in a joined group, or remove its pin, and return the raw reply bytes.
        group_pin_change_raw(group: &str, change: &crate::GroupPinChange) -> Vec<u8>);
    scoped!(
        /// Fetch the logged-in account's own profile (`getprofile`, CGI 302) as raw reply bytes.
        own_profile_raw() -> Vec<u8>);
    scoped!(
        /// Submit one or more self-profile oplog mutations (`oplog`, CGI 681) as raw reply bytes.
        own_profile_oplog_raw(ops: &[crate::own_profile::OwnProfileOplog]) -> Vec<u8>);
    scoped!(
        /// Upload a JPEG or PNG own-account profile avatar (`uploadhdheadimg`, CGI 157).
        upload_own_avatar(jpeg_bytes: &[u8]) -> crate::own_profile::UploadedAvatar);
    scoped!(
        /// Fetch or reset the logged-in account's personal QR code (`getqrcode`, CGI 168) as raw reply bytes.
        own_qr_code_raw(
            style: crate::own_profile::OwnQrCodeStyle,
            reset: bool,
            current_url: Option<&str>
        ) -> Vec<u8>);
    scoped!(
        /// Submit one group mutation and return the raw reply bytes.
        group_mutation_raw(request: &crate::GroupRpc) -> Vec<u8>);
    scoped!(
        /// Recall one sent message.
        recall_message(request: &crate::MessageRecall) -> crate::MessageRecallReply);
    scoped!(
        /// Recall several sent messages of one chat. `None` marks an unknown outcome.
        recall_messages(
            request: &crate::BatchMessageRecall
        ) -> Vec<Option<crate::MessageRecallReply>>);
    scoped!(
        /// Send one pat. A lost reply is an uncertain outcome; never retry it.
        send_pat(chat: &str, patted: &str, client_id: &str) -> crate::pat::SendPatResponse);
    scoped!(
        /// Ask for a received transfer's status. It moves no money.
        query_transfer(transfer: &crate::payments::TransferRef) -> crate::payments::TransferQuery);
    scoped!(
        /// Accept or refuse a received transfer. Never resend it after an error.
        act_on_transfer(
            transfer: &crate::payments::TransferRef,
            action: crate::payments::TransferAction
        ) -> crate::payments::TransferActionReply);
    scoped!(
        /// Inspect a red packet's cover status (`receivewxhb`). Moves no money.
        receive_red_packet(
            red_packet: &crate::red_packets::RedPacketRef
        ) -> crate::red_packets::RedPacketReceiveReply);
    scoped!(
        /// Open a red packet (`openwxhb`). Never resend it after an error.
        open_red_packet(
            request: &crate::red_packets::RedPacketOpenRequest
        ) -> crate::red_packets::RedPacketOpenReply);
    scoped!(
        /// Query a red packet's receipt totals and claim records (`qrydetailwxhb`).
        query_red_packet_detail(
            request: &crate::red_packets::RedPacketDetailRequest
        ) -> crate::red_packets::RedPacketDetailReply);
    scoped!(
        /// Create a reminder for one chat message and return its ID.
        create_message_reminder(input: &crate::message_reminders::MessageReminderInput) -> String);
    scoped!(
        /// Remove one message reminder by its ID.
        remove_message_reminder(id: &str) -> ());
    scoped!(
        /// List the message reminders that haven't fired yet.
        message_reminders() -> Vec<crate::message_reminders::PendingMessageReminder>);
    scoped!(
        /// Fetch active TextStatus icons (`textstatusgeticonconfig`, CGI 4255).
        fetch_text_status_icons(active_at: Option<u32>) -> crate::text_status::TextStatusIconCatalog);
    scoped!(
        /// Fetch recent own TextStatus records (`textstatusgetselfhistories`, CGI 4245).
        fetch_text_status_histories(limit: u32) -> Vec<crate::text_status::TextStatusEntry>);
    scoped!(
        /// Publish or update the account's own 24-hour status (`modtextstatus`, CGI 5293).
        publish_text_status(input: &crate::text_status::PublishTextStatusInput) -> crate::text_status::TextStatusEntry);
    scoped!(
        /// End the currently active 24-hour status (`textstatusdeleteselfhistory`, CGI 5967).
        clear_text_status(status_id: &str) -> ());
    scoped!(
        /// Translate texts to another language.
        translate_texts(items: &[crate::msg_translate::TranslateTextInput], target_lang: &str) -> crate::msg_translate::TranslateReply);
    scoped!(
        /// Detect the language of a text.
        detect_text_language(text: &str) -> crate::msg_translate::TextLangDetectReply);
    scoped!(
        /// Ask whether the service has the text of a voice note or wants its audio.
        check_voice_trans(input: &crate::voice_trans::VoiceTransInput) -> crate::voice_trans::CheckVoiceReply);
    scoped!(
        /// Upload `len` bytes of a voice note from byte `start`.
        upload_voice_for_trans(input: &crate::voice_trans::VoiceTransInput, start: u32, len: u32) -> crate::voice_trans::UploadVoiceTransReply);
    scoped!(
        /// Read the text recognised so far for a voice note.
        get_voice_trans_result(voice_id: &str) -> crate::voice_trans::VoiceTransResult);
    scoped!(
        /// Sync per-contact typing tickets (`bypinfosynctypingcontactticket`, CGI 17849).
        sync_typing_tickets(synckey: u64, scene: u32) -> crate::typing::TypingTicketSyncReply);
    scoped!(
        /// Read the ClawBot page after `position` (CGI 3673, `bypsync`).
        clawbot_sync(position: &[u8]) -> crate::byp_sync::BypSyncPage);
    scoped!(
        /// Tell the account's other devices a ClawBot chat was read, once.
        notify_clawbot_read(notification: &crate::SessionReadNotification) -> crate::SessionReadReply);
    scoped!(
        /// Tell the account's other devices a ClawBot chat was marked unread,
        /// or that its mark was taken away, once.
        notify_clawbot_mark(notification: &crate::SessionMarkNotification) -> crate::SessionReadReply);
    scoped!(
        /// Tell the server a conversation was read.
        notify_read_session(request: &crate::SessionReadNotification) -> crate::SessionReadReply);
    scoped!(
        /// Tell other devices of this account that a conversation was marked unread or read.
        notify_session_mark(request: &crate::SessionMarkNotification) -> crate::SessionReadReply);
    scoped!(
        /// Tell other devices of this account that Moments notices were read.
        notify_moment_notices_read(request: &crate::MomentNoticesReadNotification) -> crate::SessionReadReply);
    scoped!(
        /// Read the account's Favorites storage usage and configuration.
        favorites_info() -> crate::favorites::FavoritesInfo);
    scoped!(
        /// Read one page of a Favorites sync stream from `key`.
        favorites_sync_page(selector: crate::favorites::FavoriteSyncSelector, key: &[u8], scene: crate::favorites::FavoriteSyncScene) -> crate::favorites::FavoriteSyncPage);
    scoped!(
        /// Read the detail of up to [`crate::favorites::BATCH_GET_LIMIT`] Favorites items.
        favorites_batch_get(ids: &[u32]) -> crate::favorites::FavoriteBatch);
    scoped!(
        /// Delete up to [`crate::favorites::DELETE_LIMIT`] Favorites items. Sent once.
        favorites_delete(ids: &[u32]) -> crate::favorites::FavoriteChangeReply);
    scoped!(
        /// Add tags to Favorites items and remove them, in one request. Sent once.
        favorites_bind_tags(bindings: &[crate::favorites::FavoriteTagBinding]) -> crate::favorites::FavoriteChangeReply);
    scoped!(
        /// Rename Favorites tags. Sent once.
        favorites_rename_tags(renames: &[crate::favorites::FavoriteTagRename]) -> crate::favorites::FavoriteChangeReply);
    scoped!(
        /// Delete Favorites tags. Sent once.
        favorites_delete_tags(ids: &[u32]) -> crate::favorites::FavoriteChangeReply);
    scoped!(
        /// Star one Favorites item, or take its star away. Sent once.
        favorites_star(id: u32, starred: bool) -> crate::favorites::FavoriteChangeReply);
    scoped!(
        /// Add a Favorites item. Sent once; repeat a lost add with the same client ID.
        favorites_add(request: &crate::favorites::FavoriteAddRequest) -> crate::favorites::FavoriteAddReply);
    scoped!(
        /// Move a Favorites item's time to `update_time`, as adding it again does. Sent once.
        favorites_touch(id: u32, update_time: u32) -> crate::favorites::FavoriteTouchReply);
    scoped!(
        /// Replace a Favorites item's whole XML, as an edited note is saved. Sent once.
        favorites_edit(id: u32, xml: &str) -> crate::favorites::FavoriteEditReply);
    scoped!(
        /// Ask whether Favorites files are already on the Favorites CDN.
        favorites_check_fast_upload(checks: &[crate::favorites::FavoriteFastUploadCheck]) -> Vec<crate::favorites::FavoriteFastUploadResult>);
    scoped!(
        /// Send one shared app message.
        send_share(destination: &str, client_id: &str, created_at: u32, content: &str) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Send one app message with AppMsg field 12 (msgsource), as a Group Note is sent, and
        /// read the server create time from the reply.
        send_app_msg_with_source(params: &crate::forward::AppMsgSendParams, msg_source: Option<&str>) -> crate::forward::AppMsgSendReply);
    scoped!(
        /// Send one quoted reply.
        send_quote(destination: &str, client_id: &str, created_at: u32, content: &str, source: Option<&str>) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Reserve a file upload before sending a large file.
        reserve_file_upload(destination: &str, client_id: &str, name: &str, length: usize, md5: &str) -> crate::file_upload::FileUploadReservation);
    scoped!(
        /// Submit an uploaded file.
        send_file(destination: &str, client_id: &str, created_at: u32, upload: &crate::media::UploadedMedia, reservation: Option<&crate::file_upload::FileUploadReservation>) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Submit the uploaded standard and thumbnail copies, including an original when present.
        send_image(destination: &str, client_id: &str, upload: &crate::media::UploadedImage) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Submit the uploaded image copies as one item of a set of photos and videos.
        send_image_with_group(destination: &str, client_id: &str, upload: &crate::media::UploadedImage,
            group: Option<crate::media_send::MediaGroup>) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Submit the uploaded image copies with optional `<extcommoninfo>` metadata.
        send_image_with_options(destination: &str, client_id: &str, upload: &crate::media::UploadedImage,
            options: crate::media_send::MediaSendOptions) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Submit an uploaded video.
        send_video(destination: &str, client_id: &str, upload: &crate::media::UploadedVideo, seconds: u32) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Submit an uploaded video as one item of a set of photos and videos.
        send_video_with_group(destination: &str, client_id: &str, upload: &crate::media::UploadedVideo, seconds: u32,
            group: Option<crate::media_send::MediaGroup>) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Submit an uploaded video with optional `<extcommoninfo>` metadata.
        send_video_with_options(destination: &str, client_id: &str, upload: &crate::media::UploadedVideo, seconds: u32,
            options: crate::media_send::MediaSendOptions) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Upload and submit one encoded voice note.
        send_voice(destination: &str, client_id: &str, created_at: u32, duration_ms: u32, encoded: &[u8]) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Upload and submit one encoded voice note, optionally carrying a compact reply reference.
        send_voice_with_quote(destination: &str, client_id: &str, created_at: u32, duration_ms: u32, encoded: &[u8],
            quote: Option<crate::media_send::MediaQuote>) -> crate::media_send::MediaSendResult);
    scoped!(
        /// Submit one text message.
        send_text(destination: &str, content: &str, options: TextSendOptions) -> crate::TextSendResult);
    scoped!(
        /// Submit one direct sticker upload chunk. Journal the attempt before calling.
        upload_sticker_chunk(source: &[u8], offset: u32) -> crate::sticker_upload::StickerUploadAcknowledgement);
    scoped!(
        /// Submit one direct sticker upload chunk and return its raw acknowledgement.
        upload_sticker_chunk_raw(source: &[u8], offset: u32) -> Vec<u8>);
    scoped!(
        /// Return one custom-list or metadata reply for caller-owned receipt retention.
        custom_stickers_raw(request: &[u8]) -> Vec<u8>);
    scoped!(
        /// Submit one journaled Saved membership/placement intent and return the raw reply.
        mutate_custom_sticker(id: &str, action: &crate::custom_stickers::CustomStickerMutation) -> Vec<u8>);
    scoped!(
        /// Read a native pack-list page as raw reply bytes.
        sticker_pack_page_raw(feed: crate::sticker_packs::StickerPackFeed, cursor: &[u8]) -> Vec<u8>);
    scoped!(
        /// Read full metadata and content references for one product as raw reply bytes.
        sticker_pack_detail_raw(id: &str) -> Vec<u8>);
    scoped!(
        /// Read localized caption rows for one product as raw reply bytes.
        sticker_pack_captions_raw(id: &str) -> Vec<u8>);
    scoped!(
        /// Submit one journaled eligible-free membership change and return the raw reply.
        set_sticker_pack_membership_raw(id: &str, added: bool) -> Vec<u8>);
    scoped!(
        /// Acquire one archive locator without changing pack membership; return the raw reply.
        sticker_pack_acquisition_raw(id: &str) -> Vec<u8>);
    scoped!(
        /// Submit one journaled probe or byte continuation for a single sticker send.
        send_sticker_chunk_raw(chunk: &crate::sticker_send::StickerSendChunk<'_>) -> Vec<u8>);
    scoped!(
        /// Submit one journaled probe or byte continuation for a single sticker send,
        /// optionally carrying a compact reply reference.
        send_sticker_chunk_with_quote_raw(chunk: &crate::sticker_send::StickerSendChunk<'_>,
            quote: Option<crate::media_send::MediaQuote>) -> Vec<u8>);

    /// Submit one text message with a final check right before transport handoff.
    pub async fn send_text_guarded<F>(
        &mut self,
        destination: &str,
        content: &str,
        options: TextSendOptions,
        before_submit: F,
    ) -> Result<crate::TextSendResult>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.client
            .send_text_guarded_impl(destination, content, options, before_submit)
            .await
    }

    /// Send one message to a ClawBot chat with a final check right before
    /// transport handoff.
    pub async fn send_clawbot<F>(
        &mut self,
        destination: &str,
        client_id: &str,
        message: crate::byp_send::ClawBotMessage,
        before_submit: F,
    ) -> Result<crate::media_send::MediaSendResult>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.client
            .send_clawbot(destination, client_id, message, before_submit)
            .await
    }

    /// Submit one contact-card message (`Type` 42, 66, or 67) with a final check
    /// right before transport handoff.
    pub async fn send_contact_card_guarded<F>(
        &mut self,
        destination: &str,
        content: &str,
        msg_type: u32,
        created_at: u32,
        client_message_id: u32,
        before_submit: F,
    ) -> Result<crate::TextSendResult>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.client
            .send_contact_card_guarded_impl(
                destination,
                content,
                msg_type,
                created_at,
                client_message_id,
                before_submit,
            )
            .await
    }

    /// Submit one static location message (`Type` 48) with a final check
    /// right before transport handoff.
    pub async fn send_location_guarded<F>(
        &mut self,
        destination: &str,
        content_xml: &str,
        created_at: u32,
        client_message_id: u32,
        before_submit: F,
    ) -> Result<crate::TextSendResult>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.client
            .send_location_guarded_impl(
                destination,
                content_xml,
                created_at,
                client_message_id,
                before_submit,
            )
            .await
    }

    /// Submit one type-`49` application message over CGI `222` with a final check
    /// right before transport handoff.
    pub async fn send_app_msg_guarded<F>(
        &mut self,
        params: &crate::forward::AppMsgSendParams,
        before_submit: F,
    ) -> Result<crate::media_send::MediaSendResult>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        self.client
            .send_app_msg_guarded_impl(params, before_submit)
            .await
    }

    /// Execute one call request, retaining the verified reply before its
    /// cookie is adopted. See [`NativeClient::call_rpc_observed`].
    pub async fn call_rpc<F, O>(
        &mut self,
        route: crate::calls::host_policy::CallHostRoute,
        request: Vec<u8>,
        before_submit: F,
        retain_reply: O,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
        O: Fn(&[u8]) -> Result<()> + MaybeSend + MaybeSync + 'static,
    {
        self.client
            .call_rpc_observed_impl(route, request, before_submit, retain_reply)
            .await
    }

    /// Execute one legacy VoIP signaling request, retaining the verified reply
    /// before its cookie is adopted.
    pub async fn call_legacy_rpc<F, O>(
        &mut self,
        route: crate::calls::legacy::LegacyCallRoute,
        request: Vec<u8>,
        before_submit: F,
        retain_reply: O,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
        O: Fn(&[u8]) -> Result<()> + MaybeSend + MaybeSync + 'static,
    {
        self.client
            .call_rpc_async(
                self.client.transport.clone(),
                (route.command(), route.path()),
                request,
                self.client.options.timeout,
                before_submit,
                retain_reply,
                None::<std::future::Pending<()>>,
            )
            .await
    }

    /// Poll call notifications until a reply, `wait_timeout`, account shutdown
    /// or `cancellation` resolves. See [`NativeClient::call_live_sync_observed`].
    pub async fn call_live_sync<F, C, O>(
        &mut self,
        request: Vec<u8>,
        wait_timeout: Duration,
        before_submit: F,
        cancellation: C,
        retain_reply: O,
    ) -> Result<Vec<u8>>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
        C: Future<Output = ()> + MaybeSend + 'static,
        O: Fn(&[u8]) -> Result<()> + MaybeSend + MaybeSync + 'static,
    {
        self.client
            .call_live_sync_observed_impl(
                request,
                wait_timeout,
                before_submit,
                cancellation,
                retain_reply,
            )
            .await
    }
    scoped!(
        /// Ask WeChat to authorize an http or https address for the signed-in account
        /// (`geta8key` family).
        resolve_web_a8key(request: &crate::webview_a8key::WebA8KeyRequest) -> crate::webview_a8key::WebA8KeyResponse);
    scoped!(
        /// Read a Mini Program's public information by AppID.
        mini_program_info(app_id: &str) -> crate::miniprogram::MiniProgramInfo);
    scoped!(
        /// Ask where to download the whole package of a Mini Program's released version.
        mini_program_package_link(app_id: &str, version: u32, md5: &str) -> crate::miniprogram::MiniProgramPackageLink);
    scoped!(
        /// Fetch an Official Account's public attributes (`bizattrsync`).
        sync_official_account_attributes(username: &str, last_attr_version: &[u8]) -> crate::official_accounts::BizAttrSyncReply);
    scoped!(
        /// Trigger a custom menu click button on an Official Account (`clickcommand`, CGI 359).
        click_official_account_menu(username: &str, button_id: u32, key: &str) -> ());
    scoped!(
        /// Query read-only subscribe-message notification settings for an Official Account (`subscribemsg`, CGI 2920).
        official_account_notices(username: &str, action: crate::official_accounts::SubscribeMsgReadAction) -> crate::official_accounts::SubscribeMsgReply);
}
