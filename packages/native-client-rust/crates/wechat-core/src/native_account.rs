//! Core keeps persistence and policy; NativeClient is the sole live account owner.
use super::*;
use crate::async_bridge::block_on;
use wechat_error::codes;
use wechat_protocol::byp_sync::is_clawbot_chat;
use wechat_protocol::{AccountPersistence, AsyncAccountRequest, NativeClient};

#[path = "native_clawbot.rs"]
mod clawbot;

pub(super) struct BoundUpstream {
    client: NativeClient,
    transport: wechat_protocol::transport::ProtocolTransport,
    public_http: Arc<dyn wechat_protocol::transport::HttpTransport>,
    computer_name: String,
}

struct PersistAccount {
    store: Arc<Store>,
    shared: std::sync::Weak<CoreShared>,
    account: String,
    epoch: Option<Vec<u8>>,
    desired: Option<Vec<u8>>,
}

impl AccountPersistence for PersistAccount {
    fn persist(&self, previous: &AccountState, accepted: &AccountState) -> Result<()> {
        let shared = self.shared.upgrade().context("account runtime stopped")?;
        anyhow::ensure!(
            !shared.stopping.load(Ordering::Acquire),
            "account runtime stopped"
        );
        // This view never reads/reenters the native account registry or owner.
        let core = Core {
            store: self.store.clone(),
            shared,
            snapshot_reader: None,
            live_store: None,
        };
        let expected = self
            .store
            .runtime(&self.account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let stored = core
            .vault
            .open_record(&self.account, "account-state", &expected)?;
        let previous = zeroize::Zeroizing::new(serde_json::to_vec(previous)?);
        anyhow::ensure!(
            stored.as_slice() == previous.as_slice(),
            codes::SESSION_SUPERSEDED
        );
        core.check_state_profile(&self.account, accepted)?;
        core.prepare_call_authorization(&self.account, accepted)?;
        let sealed = core.vault.seal(
            &self.account,
            "account-state",
            &serde_json::to_vec(accepted)?,
        )?;
        // CAS includes the admitted ciphertext, logout epoch, accepted generation
        // and connection mode. Nothing that can fail runs after this commit.
        self.store.save_network_authorization(
            &self.account,
            &sealed,
            &expected,
            self.epoch.as_deref(),
            self.desired.as_deref(),
        )
    }
}

impl Core {
    pub(crate) fn native_account(
        &self,
        account: &str,
        options: NativeOptions,
    ) -> Result<NativeClient> {
        anyhow::ensure!(
            self.upstream.uses_account_owner(),
            codes::UNSUPPORTED_SIMULATOR_OPERATION
        );
        let mut owners = self
            .native_accounts
            .lock()
            .map_err(|_| anyhow::anyhow!("account manager unavailable"))?;
        anyhow::ensure!(
            !self.stopping.load(Ordering::Acquire),
            "account runtime stopped"
        );
        if let Some(owner) = owners.get(account) {
            return owner
                .as_ref()
                .context("account runtime stopped")?
                .with_request_options(options);
        }
        anyhow::ensure!(
            self.store.runtime(account, "logged-out")?.is_none(),
            codes::AUTH_REQUIRED
        );
        let state = self.checked_saved_state(account)?;
        let persistence = Arc::new(PersistAccount {
            store: self.store.clone(),
            shared: Arc::downgrade(&self.shared),
            account: account.into(),
            epoch: self.store.runtime(account, "logout-epoch")?,
            desired: self.store.runtime(account, "desired")?,
        });
        let transport = self
            .upstream
            .protocol_transport()
            .context("Native account owners need the upstream's protocol transport")?;
        let client = NativeClient::from_account_with_transport_and_persistence(
            state,
            NativeOptions::default(),
            transport,
            persistence,
        )?;
        owners.insert(account.into(), Some(client.clone()));
        client.with_request_options(options)
    }

    pub(crate) fn account_upstream(
        &self,
        account: &str,
    ) -> Result<Arc<dyn crate::upstream::Upstream>> {
        if !self.upstream.uses_account_owner() {
            return Ok(self.upstream.clone());
        }
        Ok(Arc::new(BoundUpstream {
            client: self.native_account(account, NativeOptions::default())?,
            transport: self
                .upstream
                .protocol_transport()
                .context("Native account owners need the upstream's protocol transport")?,
            public_http: crate::upstream::public_media_http(&*self.upstream)?,
            computer_name: self.computer_name(),
        }))
    }

    /// Keep a stopped tombstone until an explicit login/replacement accepts a
    /// new generation. Lazy lookup must never reopen an account after a fence.
    pub(crate) fn stop_native_account(&self, account: &str) {
        if !self.upstream.uses_account_owner() {
            return;
        }
        if let Ok(mut owners) = self.native_accounts.lock() {
            if let Some(Some(client)) = owners.insert(account.into(), None) {
                let _ = client.stop();
            }
        }
    }

    pub(crate) fn reset_native_account(&self, account: &str) {
        if let Ok(mut owners) = self.native_accounts.lock() {
            if let Some(Some(client)) = owners.remove(account) {
                let _ = client.stop();
            }
        }
    }

    pub(super) fn stop_native_accounts(&self) {
        if let Ok(mut owners) = self.native_accounts.lock() {
            for owner in owners.values_mut() {
                if let Some(client) = owner.take() {
                    let _ = client.stop();
                }
            }
        }
    }

    pub(crate) fn native_account_lease(
        &self,
        account: &str,
    ) -> Result<Option<wechat_protocol::AccountLease>> {
        let owners = self
            .native_accounts
            .lock()
            .map_err(|_| anyhow::anyhow!("account manager unavailable"))?;
        match owners.get(account) {
            Some(Some(client)) => Ok(Some(client.account_lease()?)),
            Some(None) => bail!("account runtime stopped"),
            None => Ok(None),
        }
    }

    pub(super) fn native_clients(&self) -> Vec<NativeClient> {
        self.native_accounts
            .lock()
            .map(|owners| owners.values().filter_map(Clone::clone).collect())
            .unwrap_or_default()
    }

    pub(super) fn native_account_snapshot(&self, account: &str) -> Result<Option<AccountState>> {
        let owners = self
            .native_accounts
            .lock()
            .map_err(|_| anyhow::anyhow!("account manager unavailable"))?;
        owners
            .get(account)
            .and_then(Option::as_ref)
            .map(NativeClient::export_account_state)
            .transpose()
    }

    /// Core's post-response journal/projection phase must not write a stale
    /// cookie over a later accepted response. NativeClient already committed it.
    pub(super) fn persisted_native_state(
        &self,
        account: &str,
        returned: &AccountState,
    ) -> Result<Option<AccountState>> {
        {
            let owners = self
                .native_accounts
                .lock()
                .map_err(|_| anyhow::anyhow!("account manager unavailable"))?;
            if let Some(Some(client)) = owners.get(account) {
                anyhow::ensure!(
                    client.account_status()?.lifecycle == wechat_protocol::AccountLifecycle::Active,
                    codes::SESSION_SUPERSEDED
                );
            }
        }
        let Some(current) = self.native_account_snapshot(account)? else {
            return Ok(None);
        };
        let stored = self.state_unfenced(account)?;
        let current_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&current)?);
        let stored_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&stored)?);
        anyhow::ensure!(
            current_bytes.as_slice() == stored_bytes.as_slice(),
            codes::SESSION_SUPERSEDED
        );
        let mut current_without_cookie = current.clone();
        let mut returned = returned.clone();
        current_without_cookie.cookie.fill(0);
        current_without_cookie.cookie.clear();
        returned.cookie.fill(0);
        returned.cookie.clear();
        let current_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&current_without_cookie)?);
        let returned_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&returned)?);
        anyhow::ensure!(
            current_bytes.as_slice() == returned_bytes.as_slice(),
            codes::SESSION_SUPERSEDED
        );
        Ok(Some(current))
    }

    /// The account's CDN with `config` on the daemon's native async transport.
    pub(crate) fn native_media_transport(
        &self,
        config: wechat_protocol::media::CdnConfig,
    ) -> Result<crate::upstream::media::NativeMediaTransport> {
        let transport = self
            .upstream
            .protocol_transport()
            .context(codes::UNSUPPORTED_SIMULATOR_OPERATION)?;
        crate::upstream::media::NativeMediaTransport::new(config, &transport)
    }

    pub(crate) fn native_request<T>(
        &self,
        account: &str,
        snapshot: &mut AccountState,
        operation: impl AsyncFnOnce(&mut AsyncAccountRequest) -> Result<T>,
    ) -> Result<T> {
        mirror(
            &self.native_account(account, NativeOptions::default())?,
            snapshot,
            operation,
        )
    }
}

fn mirror<T>(
    client: &NativeClient,
    snapshot: &mut AccountState,
    operation: impl AsyncFnOnce(&mut AsyncAccountRequest) -> Result<T>,
) -> Result<T> {
    // Preserve verified operation receipts independently from credential
    // installation. A local fence cannot turn an accepted send into an unknown
    // send. Core still checks its own fence before journal/profile completion.
    let mut response = None;
    let committed = block_on(client.request(async |request| {
        response = Some(operation(request).await);
        Ok(())
    }));
    if committed
        .as_ref()
        .is_err_and(|error| error.is::<wechat_protocol::AccountPersistenceFailed>())
    {
        // Fail admission closed on storage failure, without renewing or retrying.
        client.stop()?;
    }
    if let Ok(accepted) = client.export_account_state() {
        *snapshot = accepted;
    }
    match response {
        Some(response) => response,
        None => {
            committed?;
            bail!("Account request produced no outcome")
        }
    }
}

/// Fetch a fresh [`wechat_protocol::media::CdnConfig`] asynchronously on
/// `client`, renewing the session once on a media auth rejection.
async fn load_cdn_config_async(
    client: &NativeClient,
    computer_name: &str,
) -> Result<wechat_protocol::media::CdnConfig> {
    let request_once = || async {
        let mut response = None;
        let committed = client
            .request(async |request| {
                response = Some(request.cdn_config().await);
                Ok(())
            })
            .await;
        if committed
            .as_ref()
            .is_err_and(|error| error.is::<wechat_protocol::AccountPersistenceFailed>())
        {
            client.stop()?;
            return Err(committed.unwrap_err());
        }
        match response {
            Some(result) => result,
            None => {
                committed?;
                bail!("Account request produced no outcome")
            }
        }
    };
    match request_once().await {
        Ok(config) => Ok(config),
        Err(error) if crate::media::is_media_auth_rejected(&error) => {
            if let Err(renew_error) = client.renew_session(computer_name).await {
                if renew_error.is::<wechat_protocol::AccountPersistenceFailed>() {
                    client.stop()?;
                }
                return Err(renew_error);
            }
            request_once().await
        }
        Err(error) => Err(error),
    }
}

/// Name the Channels lookup step for a failure that has no more specific media code, so a
/// failed job says where it stopped. The code is static; error details stay out of it.
fn channels_stage(error: anyhow::Error, stage: &'static str) -> anyhow::Error {
    if crate::media::classify_error(&error) == "media_processing_failed" {
        error.context(stage)
    } else {
        error
    }
}

/// True only when a `channels_media` failure with a cached H5 ticket looks like
/// an expired/rejected ticket or session auth failure, never on storage/fence
/// failures or terminal post-level errors (where the ticket was already accepted).
fn should_refresh_channels_ticket(error: &anyhow::Error) -> bool {
    if error.is::<wechat_protocol::AccountPersistenceFailed>()
        || wechat_error::codes::SESSION_SUPERSEDED.is_in(error)
        || wechat_error::codes::CHANNELS_POST_UNAVAILABLE.is_in(error)
        || wechat_error::codes::CHANNELS_UNSUPPORTED_MEDIA.is_in(error)
    {
        return false;
    }
    crate::media::is_media_auth_rejected(error)
        || wechat_protocol::ServiceRejected::find(error).is_some_and(|rejected| {
            matches!(
                rejected.service,
                wechat_protocol::Service::Channels | wechat_protocol::Service::ChannelsDetail
            )
        })
}

/// Shared ticket-reuse and one-time refresh control flow for Channels media
/// resolution. Reuses `cached_ticket` when present, refreshes once via
/// `fetch_ticket` only on ticket/auth rejections, and propagates terminal post
/// or persistence errors without evicting a valid cached ticket.
fn resolve_channels_media_flow<C, P, T: Clone>(
    ctx: &mut C,
    cached_ticket: &mut Option<T>,
    page: P,
    mut fetch_media: impl FnMut(&mut C, &T, &P) -> Result<wechat_protocol::ChannelsMedia>,
    mut fetch_ticket: impl FnMut(&mut C) -> Result<T>,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<(wechat_protocol::ChannelsMedia, bool)> {
    if let Some(ticket) = cached_ticket.clone() {
        match fetch_media(ctx, &ticket, &page) {
            Ok(media) => {
                drop((ticket, page));
                checkpoint()?;
                return Ok((media, false));
            }
            Err(error) if should_refresh_channels_ticket(&error) => {
                *cached_ticket = None;
                checkpoint()?;
            }
            Err(error) => {
                drop((ticket, page));
                return Err(channels_stage(error, "channels_detail_failed"));
            }
        }
    }
    let ticket = fetch_ticket(ctx)?;
    checkpoint()?;
    let media = fetch_media(ctx, &ticket, &page)
        .map_err(|error| channels_stage(error, "channels_detail_failed"))?;
    *cached_ticket = Some(ticket);
    drop(page);
    checkpoint()?;
    Ok((media, true))
}

macro_rules! forward {
    ($name:ident($($arg:ident: $ty:ty),*) -> $result:ty => $method:ident) => {
        fn $name(&self, state: &mut AccountState, $($arg: $ty),*) -> Result<$result> {
            mirror(&self.client, state, async |request| request.$method($($arg),*).await)
        }
    };
}

impl crate::upstream::Upstream for BoundUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn native(&self, options: NativeOptions) -> Result<NativeClient> {
        self.client.with_request_options(options)
    }
    fn protocol_transport(&self) -> Option<wechat_protocol::transport::ProtocolTransport> {
        Some(self.transport.clone())
    }
    fn public_media_http(&self) -> Option<Arc<dyn wechat_protocol::transport::HttpTransport>> {
        Some(self.public_http.clone())
    }
    forward!(sync(cursor: &[u8]) -> wechat_protocol::SyncBatch => sync);
    forward!(heartbeat(cursor: &[u8]) -> wechat_protocol::Heartbeat => heartbeat);
    forward!(group_mutation_raw(request: &wechat_protocol::GroupRpc) -> Vec<u8> => group_mutation_raw);
    forward!(group_detail_raw(room: &str) -> Vec<u8> => group_detail_raw);
    forward!(group_pin_change_raw(
        room: &str,
        change: &wechat_protocol::GroupPinChange
    ) -> Vec<u8> => group_pin_change_raw);
    forward!(group_qr_code_raw(room: &str) -> Vec<u8> => group_qr_code_raw);
    forward!(own_profile_raw() -> Vec<u8> => own_profile_raw);
    forward!(own_profile_oplog_raw(
        ops: &[wechat_protocol::own_profile::OwnProfileOplog]
    ) -> Vec<u8> => own_profile_oplog_raw);
    forward!(upload_own_avatar(
        image_bytes: &[u8]
    ) -> wechat_protocol::own_profile::UploadedAvatar => upload_own_avatar);
    forward!(own_qr_code_raw(
        style: wechat_protocol::own_profile::OwnQrCodeStyle,
        reset: bool,
        current_url: Option<&str>
    ) -> Vec<u8> => own_qr_code_raw);
    fn download_own_cover(&self, _state: &mut AccountState, url: &str) -> Result<Vec<u8>> {
        let source = wechat_protocol::moments::SnsMediaSource {
            kind: wechat_protocol::moments::SnsMediaKind::Image,
            url: url.to_owned(),
            key: 0,
            enc_idx: 0,
            token: String::new(),
            enc_key: None,
            md5: None,
        };
        block_on(wechat_protocol::moments::download_sns_media_async(
            &source,
            &*self.public_http,
        ))?
        .into_plain()
    }
    fn upload_own_cover(
        &self,
        state: &mut AccountState,
        prepared: &wechat_media::PreparedMomentsCover,
        offset: i32,
    ) -> Result<u64> {
        let own_username = state.own_username.clone();
        let routes = mirror(&self.client, state, async |scoped| {
            scoped.moments_cdn_routes().await
        })?;
        let now_ms = self.transport.clock.unix_time_ms()?;
        let now_secs = u32::try_from(now_ms / 1000).unwrap_or(0);
        let thumb_upload = wechat_protocol::moments::SnsUpload {
            kind: wechat_protocol::moments::SnsUploadKind::Photo,
            data: prepared.thumb.bytes.clone(),
            file_key: wechat_protocol::moments::sns_photo_file_key(now_ms, 0),
            width: prepared.thumb.width,
            height: prepared.thumb.height,
            cover: None,
        };
        let thumb_up = block_on(wechat_protocol::moments::upload_sns(
            &routes,
            &thumb_upload,
            &*self.transport.streams,
            Duration::from_secs(30),
        ))?;
        let cover_upload = wechat_protocol::moments::SnsUpload {
            kind: wechat_protocol::moments::SnsUploadKind::Photo,
            data: prepared.cover.bytes.clone(),
            file_key: wechat_protocol::moments::sns_photo_file_key(now_ms, 1),
            width: prepared.cover.width,
            height: prepared.cover.height,
            cover: None,
        };
        let cover_up = block_on(wechat_protocol::moments::upload_sns(
            &routes,
            &cover_upload,
            &*self.transport.streams,
            Duration::from_secs(30),
        ))?;
        let content = wechat_protocol::moments::PostContent::Cover {
            thumb: wechat_protocol::moments::PostMedia::new(
                thumb_up.url,
                thumb_up.thumb_url,
                thumb_up.md5,
                (prepared.thumb.width, prepared.thumb.height),
                thumb_up.total_size,
            ),
            cover: wechat_protocol::moments::PostMedia::new(
                cover_up.url,
                cover_up.thumb_url,
                cover_up.md5,
                (prepared.cover.width, prepared.cover.height),
                cover_up.total_size,
            ),
            offset,
        };
        let client_id = wechat_protocol::moments::post_client_id(now_secs, &content);
        let object = wechat_protocol::moments::PostObject::new(
            own_username,
            now_secs,
            String::new(),
            content,
        );
        let request = wechat_protocol::moments::PostRequest::new(
            object,
            client_id,
            wechat_protocol::moments::PostVisibility::Everyone,
            vec![],
        );
        let posted = mirror(&self.client, state, async |scoped| {
            scoped.moments_post(&request).await
        })?;
        Ok(posted.id)
    }
    forward!(resolve_web_a8key(
        request: &wechat_protocol::webview_a8key::WebA8KeyRequest
    ) -> wechat_protocol::webview_a8key::WebA8KeyResponse => resolve_web_a8key);
    forward!(mini_program_info(app_id: &str) -> wechat_protocol::miniprogram::MiniProgramInfo => mini_program_info);
    forward!(mini_program_package_link(
        app_id: &str,
        version: u32,
        md5: &str
    ) -> wechat_protocol::miniprogram::MiniProgramPackageLink => mini_program_package_link);
    forward!(sync_official_account_attributes(
        username: &str,
        last_attr_version: &[u8]
    ) -> wechat_protocol::official_accounts::BizAttrSyncReply => sync_official_account_attributes);
    forward!(official_account_notices(
        username: &str,
        action: wechat_protocol::official_accounts::SubscribeMsgReadAction
    ) -> wechat_protocol::official_accounts::SubscribeMsgReply => official_account_notices);
    forward!(receive_red_packet(
        red_packet: &wechat_protocol::red_packets::RedPacketRef
    ) -> wechat_protocol::red_packets::RedPacketReceiveReply => receive_red_packet);
    forward!(open_red_packet(
        request: &wechat_protocol::red_packets::RedPacketOpenRequest
    ) -> wechat_protocol::red_packets::RedPacketOpenReply => open_red_packet);
    forward!(query_red_packet_detail(
        request: &wechat_protocol::red_packets::RedPacketDetailRequest
    ) -> wechat_protocol::red_packets::RedPacketDetailReply => query_red_packet_detail);
    forward!(create_message_reminder(
        input: &wechat_protocol::message_reminders::MessageReminderInput
    ) -> String => create_message_reminder);
    forward!(remove_message_reminder(id: &str) -> () => remove_message_reminder);
    forward!(message_reminders(
    ) -> Vec<wechat_protocol::message_reminders::PendingMessageReminder> => message_reminders);
    forward!(fetch_text_status_icons(
        active_at: Option<u32>
    ) -> wechat_protocol::text_status::TextStatusIconCatalog => fetch_text_status_icons);
    forward!(fetch_text_status_histories(
        limit: u32
    ) -> Vec<wechat_protocol::text_status::TextStatusEntry> => fetch_text_status_histories);
    forward!(publish_text_status(
        input: &wechat_protocol::text_status::PublishTextStatusInput
    ) -> wechat_protocol::text_status::TextStatusEntry => publish_text_status);
    forward!(clear_text_status(status_id: &str) -> () => clear_text_status);
    forward!(translate_texts(
        items: &[wechat_protocol::msg_translate::TranslateTextInput],
        target_lang: &str
    ) -> wechat_protocol::msg_translate::TranslateReply => translate_texts);
    forward!(detect_text_language(
        text: &str
    ) -> wechat_protocol::msg_translate::TextLangDetectReply => detect_text_language);
    forward!(check_voice_trans(
        input: &wechat_protocol::voice_trans::VoiceTransInput
    ) -> wechat_protocol::voice_trans::CheckVoiceReply => check_voice_trans);
    forward!(upload_voice_for_trans(
        input: &wechat_protocol::voice_trans::VoiceTransInput,
        start: u32,
        len: u32
    ) -> wechat_protocol::voice_trans::UploadVoiceTransReply => upload_voice_for_trans);
    forward!(get_voice_trans_result(
        voice_id: &str
    ) -> wechat_protocol::voice_trans::VoiceTransResult => get_voice_trans_result);
    forward!(contact_rpc_raw(request: &wechat_protocol::ContactRpc) -> Vec<u8> => contact_rpc_raw);
    forward!(lookup_room_raw(room: &str, version: u32) -> Vec<u8> => lookup_room_raw);
    forward!(lookup_room_receipt(room: &str, version: u32) -> wechat_protocol::MetadataReply<wechat_protocol::RoomRoster> => lookup_room_receipt);
    forward!(lookup_contacts_raw(ids: &[String]) -> Vec<u8> => lookup_contacts_raw);
    forward!(lookup_openim_contact_raw(username: &str, room: Option<&str>, ticket: Option<&str>) -> Vec<u8> => lookup_openim_contact_raw);
    forward!(favorites_info() -> wechat_protocol::favorites::FavoritesInfo => favorites_info);
    forward!(favorites_sync_page(
        selector: wechat_protocol::favorites::FavoriteSyncSelector,
        key: &[u8],
        scene: wechat_protocol::favorites::FavoriteSyncScene
    ) -> wechat_protocol::favorites::FavoriteSyncPage => favorites_sync_page);
    forward!(favorites_batch_get(ids: &[u32]) -> wechat_protocol::favorites::FavoriteBatch => favorites_batch_get);
    fn moments(
        &self,
        state: &mut AccountState,
        request: &crate::moments_upstream::MomentsRequest,
    ) -> Result<crate::moments_upstream::MomentsReply> {
        mirror(&self.client, state, async |scoped| {
            request.send(scoped).await
        })
    }
    fn moments_cdn_download(
        &self,
        routes: &wechat_protocol::moments::SnsCdnRoutes,
        source: &wechat_protocol::moments::SnsMediaSource,
        target: wechat_protocol::moments::SnsDownloadTarget,
    ) -> Result<(
        wechat_protocol::moments::SnsMediaReply,
        wechat_protocol::moments::SnsCdnDownloadNotes,
    )> {
        block_on(wechat_protocol::moments::download_sns_video_cdn(
            routes,
            source,
            target,
            &*self.transport.streams,
            &*self.public_http,
            &*self.transport.clock,
        ))
    }
    fn moments_upload(
        &self,
        routes: &wechat_protocol::moments::SnsCdnRoutes,
        upload: &wechat_protocol::moments::SnsUpload,
    ) -> Result<wechat_protocol::moments::SnsUploaded> {
        // Each read or write may wait up to 120 seconds, as for chat uploads.
        block_on(wechat_protocol::moments::upload_sns(
            routes,
            upload,
            &*self.transport.streams,
            std::time::Duration::from_secs(120),
        ))
    }
    forward!(favorites_delete(ids: &[u32]) -> wechat_protocol::favorites::FavoriteChangeReply => favorites_delete);
    forward!(favorites_bind_tags(bindings: &[wechat_protocol::favorites::FavoriteTagBinding]) -> wechat_protocol::favorites::FavoriteChangeReply => favorites_bind_tags);
    forward!(favorites_rename_tags(renames: &[wechat_protocol::favorites::FavoriteTagRename]) -> wechat_protocol::favorites::FavoriteChangeReply => favorites_rename_tags);
    forward!(favorites_delete_tags(ids: &[u32]) -> wechat_protocol::favorites::FavoriteChangeReply => favorites_delete_tags);
    forward!(favorites_star(id: u32, starred: bool) -> wechat_protocol::favorites::FavoriteChangeReply => favorites_star);
    forward!(favorites_add(request: &wechat_protocol::favorites::FavoriteAddRequest) -> wechat_protocol::favorites::FavoriteAddReply => favorites_add);
    forward!(favorites_touch(id: u32, update_time: u32) -> wechat_protocol::favorites::FavoriteTouchReply => favorites_touch);
    forward!(favorites_edit(id: u32, xml: &str) -> wechat_protocol::favorites::FavoriteEditReply => favorites_edit);
    forward!(favorites_check_fast_upload(checks: &[wechat_protocol::favorites::FavoriteFastUploadCheck]) -> Vec<wechat_protocol::favorites::FavoriteFastUploadResult> => favorites_check_fast_upload);
    fn favorites_upload(
        &self,
        state: &mut AccountState,
        prepared: &wechat_protocol::favorites::PreparedFavoriteSource,
    ) -> Result<wechat_protocol::favorites::FavoriteCdnFile> {
        let outcome = block_on(async {
            let mut configuration =
                load_cdn_config_async(&self.client, &self.computer_name).await?;
            let cdn = wechat_protocol::media::CdnClient::new(
                configuration.clone(),
                crate::upstream::media::CDN_TIMEOUT,
            )?;
            configuration.auth_key.fill(0);
            cdn.upload_favorite_source_with_refresh_async(
                prepared,
                &*self.transport.http,
                &*self.transport.clock,
                || load_cdn_config_async(&self.client, &self.computer_name),
            )
            .await
        });
        if let Ok(accepted) = self.client.export_account_state() {
            *state = accepted;
        }
        outcome
    }
    forward!(download_voice(server_id: u64, length: u32, offset: u32) -> wechat_protocol::VoiceChunk => download_voice_chunk);
    forward!(download_app_attach(request: &wechat_protocol::AppAttachRequest) -> wechat_protocol::AppAttachChunk => download_app_attach_chunk);
    fn notify_read(
        &self,
        state: &mut AccountState,
        request: &wechat_protocol::SessionReadNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        let clawbot = is_clawbot_chat(&request.peer_username);
        mirror(&self.client, state, async |upstream| {
            if clawbot {
                upstream.notify_clawbot_read(request).await
            } else {
                upstream.notify_read_session(request).await
            }
        })
    }
    forward!(sync_typing_tickets(synckey: u64, scene: u32) -> wechat_protocol::typing::TypingTicketSyncReply => sync_typing_tickets);
    forward!(clawbot_sync(position: &[u8]) -> wechat_protocol::byp_sync::BypSyncPage => clawbot_sync);
    fn notify_session_mark(
        &self,
        state: &mut AccountState,
        request: &wechat_protocol::SessionMarkNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        let clawbot = is_clawbot_chat(&request.peer_username);
        mirror(&self.client, state, async |upstream| {
            if clawbot {
                upstream.notify_clawbot_mark(request).await
            } else {
                upstream.notify_session_mark(request).await
            }
        })
    }
    forward!(notify_moment_notices_read(request: &wechat_protocol::MomentNoticesReadNotification) -> wechat_protocol::SessionReadReply => notify_moment_notices_read);
    forward!(send_share(destination: &str, client_id: &str, created_at: u32, content: &str) -> wechat_protocol::media_send::MediaSendResult => send_share);
    forward!(send_quote(destination: &str, client_id: &str, created_at: u32, content: &str, source: Option<&str>) -> wechat_protocol::media_send::MediaSendResult => send_quote);
    fn send_app_msg_with_source(
        &self,
        state: &mut AccountState,
        params: &wechat_protocol::forward::AppMsgSendParams,
        msg_source: Option<&str>,
    ) -> Result<(wechat_protocol::media_send::MediaSendResult, Option<u32>)> {
        let reply = mirror(&self.client, state, async |request| {
            request.send_app_msg_with_source(params, msg_source).await
        })?;
        Ok((reply.result, reply.server_create_time))
    }

    fn send_text(
        &self,
        state: &mut AccountState,
        destination: &str,
        content: &str,
        created_at: u32,
        client_message_id: u32,
    ) -> Result<wechat_protocol::TextSendResult> {
        self.send_text_guarded(
            state,
            destination,
            content,
            created_at,
            client_message_id,
            Box::new(|| Ok(())),
        )
    }
    fn send_text_with_source(
        &self,
        state: &mut AccountState,
        destination: &str,
        content: &str,
        created_at: u32,
        client_message_id: u32,
        source: &str,
    ) -> Result<wechat_protocol::TextSendResult> {
        mirror(&self.client, state, async |request| {
            request
                .send_text(
                    destination,
                    content,
                    wechat_protocol::TextSendOptions {
                        created_at,
                        client_message_id,
                        source: Some(source.into()),
                    },
                )
                .await
        })
    }
    fn send_text_guarded(
        &self,
        state: &mut AccountState,
        destination: &str,
        content: &str,
        created_at: u32,
        client_message_id: u32,
        before_submit: crate::upstream::TextSendGuard,
    ) -> Result<wechat_protocol::TextSendResult> {
        if is_clawbot_chat(destination) {
            let id = client_message_id.to_string();
            let message = wechat_protocol::byp_send::ClawBotMessage::Text(content.into());
            let sent = self.send_clawbot(state, destination, &id, message, before_submit)?;
            return Ok(clawbot::text_result(sent));
        }
        mirror(&self.client, state, async |request| {
            request
                .send_text_guarded(
                    destination,
                    content,
                    wechat_protocol::TextSendOptions {
                        created_at,
                        client_message_id,
                        source: None,
                    },
                    before_submit,
                )
                .await
        })
    }
    fn send_contact_card(
        &self,
        state: &mut AccountState,
        destination: &str,
        content: &str,
        msg_type: u32,
        created_at: u32,
        client_message_id: u32,
    ) -> Result<wechat_protocol::TextSendResult> {
        mirror(&self.client, state, async |request| {
            request
                .send_contact_card_guarded(
                    destination,
                    content,
                    msg_type,
                    created_at,
                    client_message_id,
                    || Ok(()),
                )
                .await
        })
    }
    fn send_location(
        &self,
        state: &mut AccountState,
        destination: &str,
        content: &str,
        created_at: u32,
        client_message_id: u32,
    ) -> Result<wechat_protocol::TextSendResult> {
        mirror(&self.client, state, async |request| {
            request
                .send_location_guarded(destination, content, created_at, client_message_id, || {
                    Ok(())
                })
                .await
        })
    }
    fn send_pat(
        &self,
        state: &mut AccountState,
        chat: &str,
        patted: &str,
        client_id: &str,
    ) -> Result<wechat_protocol::pat::SendPatResponse> {
        mirror(&self.client, state, async |request| {
            request.send_pat(chat, patted, client_id).await
        })
    }
    fn send_app_msg(
        &self,
        state: &mut AccountState,
        params: &wechat_protocol::forward::AppMsgSendParams,
    ) -> Result<wechat_protocol::media_send::MediaSendResult> {
        mirror(&self.client, state, async |request| {
            request.send_app_msg_guarded(params, || Ok(())).await
        })
    }
    fn renew_session(&self, _state: &AccountState, computer_name: &str) -> Result<AccountState> {
        if let Err(error) = block_on(self.client.renew_session(computer_name)) {
            if error.is::<wechat_protocol::AccountPersistenceFailed>() {
                self.client.stop()?;
            }
            return Err(error);
        }
        self.client.export_account_state()
    }
    fn resolve_cdn_config(
        &self,
        state: &mut AccountState,
        route: Option<wechat_protocol::media::LargeCdnRoute>,
    ) -> Result<wechat_protocol::media::CdnConfig> {
        let load = |state: &mut AccountState| {
            mirror(&self.client, state, async |request| match route {
                Some(route) => request.large_cdn_config(route).await,
                None => request.cdn_config().await,
            })
        };
        match load(state) {
            Ok(value) => Ok(value),
            Err(error) if crate::media::is_media_auth_rejected(&error) => {
                *state = self.renew_session(state, &self.computer_name)?;
                load(state)
            }
            Err(error) => Err(error),
        }
    }
    fn media_transport_route(
        &self,
        state: &mut AccountState,
        route: Option<wechat_protocol::media::LargeCdnRoute>,
    ) -> Result<Box<dyn crate::upstream::media::MediaTransport>> {
        let mut configuration = self.resolve_cdn_config(state, route)?;
        let transport = crate::upstream::media::NativeMediaTransport::new(
            configuration.clone(),
            &self.transport,
        )?;
        configuration.auth_key.fill(0);
        Ok(Box::new(transport))
    }
    fn resolve_channels_media(
        &self,
        state: &mut AccountState,
        post: &wechat_protocol::ChannelsPost,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<wechat_protocol::ChannelsMedia> {
        self.resolve_channels_media_with_ticket(state, post, &mut None, checkpoint)
            .map(|(media, _)| media)
    }
    fn resolve_channels_media_with_ticket(
        &self,
        state: &mut AccountState,
        post: &wechat_protocol::ChannelsPost,
        cached_ticket: &mut Option<wechat_protocol::ChannelsTicket>,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<(wechat_protocol::ChannelsMedia, bool)> {
        // Fresh page address per resolution; nothing credential-bearing is persisted.
        // An ephemeral in-memory H5 ticket is reused within its advertised lifetime
        // and refreshed automatically once if rejected by `channels_media`.
        let mut renewed = false;
        let page = loop {
            match mirror(&self.client, state, async |request| {
                request.channels_page(post).await
            }) {
                Ok(page) => break page,
                Err(error) if !renewed && crate::media::is_media_auth_rejected(&error) => {
                    *state = self.renew_session(state, &self.computer_name)?;
                    *cached_ticket = None;
                    renewed = true;
                }
                Err(error) => return Err(channels_stage(error, "channels_page_failed")),
            }
        };
        checkpoint()?;
        resolve_channels_media_flow(
            state,
            cached_ticket,
            page,
            |state, ticket, page| {
                mirror(&self.client, state, async |request| {
                    request.channels_media(post, ticket, page).await
                })
            },
            |state| loop {
                match mirror(&self.client, state, async |request| {
                    request.channels_ticket().await
                }) {
                    Ok(ticket) => return Ok(ticket),
                    Err(error) if !renewed && crate::media::is_media_auth_rejected(&error) => {
                        *state = self.renew_session(state, &self.computer_name)?;
                        renewed = true;
                    }
                    Err(error) => return Err(channels_stage(error, "channels_ticket_failed")),
                }
            },
            checkpoint,
        )
    }
    fn submit_media(
        &self,
        state: &mut AccountState,
        input: crate::upstream::media::MediaSubmission<'_>,
    ) -> Result<wechat_protocol::media_send::MediaSendResult> {
        use crate::upstream::media::MediaBody;
        if is_clawbot_chat(input.destination) {
            return self.submit_clawbot_media(state, input);
        }
        let mut options = wechat_protocol::media_send::MediaSendOptions::new();
        if let Some(group) = input.group {
            options = options.with_group(group);
        }
        if let Some(ref quote) = input.quote {
            options = options.with_quote(quote.clone());
        }
        mirror(&self.client, state, async |request| match input.body {
            MediaBody::File {
                upload,
                reservation,
            } => {
                request
                    .send_file(
                        input.destination,
                        input.client_id,
                        input.created_at,
                        upload,
                        reservation,
                    )
                    .await
            }
            MediaBody::Image(upload) => {
                request
                    .send_image_with_options(input.destination, input.client_id, upload, options)
                    .await
            }
            MediaBody::Video { upload, seconds } => {
                request
                    .send_video_with_options(
                        input.destination,
                        input.client_id,
                        upload,
                        seconds,
                        options,
                    )
                    .await
            }
            MediaBody::UploadedVoice { .. } => {
                anyhow::bail!("Only a ClawBot chat takes an uploaded voice note")
            }
            MediaBody::Voice {
                encoded,
                duration_ms,
            } => {
                request
                    .send_voice_with_quote(
                        input.destination,
                        input.client_id,
                        input.created_at,
                        duration_ms,
                        encoded,
                        input.quote,
                    )
                    .await
            }
        })
    }
    fn push_connection(
        &self,
        _state: &AccountState,
    ) -> Result<Box<dyn crate::upstream::PushConnection>> {
        Ok(Box::new(BoundPush {
            client: self.client.clone(),
            connection: block_on(self.client.open_push_connection())?,
        }))
    }
}

struct BoundPush {
    client: NativeClient,
    connection: wechat_protocol::AsyncPushConnection,
}
impl crate::upstream::PushConnection for BoundPush {
    fn heartbeat(
        &mut self,
        state: &mut AccountState,
        cursor: &[u8],
    ) -> Result<wechat_protocol::Heartbeat> {
        let reply = block_on(self.connection.heartbeat(cursor));
        if reply
            .as_ref()
            .is_err_and(|error| error.is::<wechat_protocol::AccountPersistenceFailed>())
        {
            self.client.stop()?;
        }
        *state = self.client.export_account_state()?;
        reply
    }
    fn sync(
        &mut self,
        state: &mut AccountState,
        cursor: &[u8],
        scene: u32,
    ) -> Result<wechat_protocol::SyncBatch> {
        let reply = block_on(self.connection.sync(cursor, scene));
        if reply
            .as_ref()
            .is_err_and(|error| error.is::<wechat_protocol::AccountPersistenceFailed>())
        {
            self.client.stop()?;
        }
        *state = self.client.export_account_state()?;
        reply
    }
    fn poll(&mut self, timeout: Duration) -> Result<Option<wechat_protocol::push::Notification>> {
        block_on(self.connection.poll(timeout))
    }
    fn sends_sticker_chunks(&self) -> bool {
        true
    }
    fn sticker_chunk_size(&self) -> wechat_protocol::sticker_send::StickerChunkSize {
        wechat_protocol::sticker_send::StickerChunkSize::LongLink
    }
    fn send_sticker_chunk(
        &mut self,
        chunk: &wechat_protocol::sticker_send::StickerSendChunk<'_>,
        size: wechat_protocol::sticker_send::StickerChunkSize,
        quote: Option<wechat_protocol::media_send::MediaQuote>,
    ) -> Result<Vec<u8>> {
        let reply = block_on(
            self.connection
                .send_sticker_chunk_with_quote_raw(chunk, size, quote),
        );
        if reply
            .as_ref()
            .is_err_and(|error| error.is::<wechat_protocol::AccountPersistenceFailed>())
        {
            self.client.stop()?;
        }
        reply
    }
    fn send_typing(
        &mut self,
        status: wechat_protocol::typing::TypingStatus,
        receiver: &str,
        ticket: &[u8],
    ) -> Result<()> {
        let reply = block_on(self.connection.send_typing(status, receiver, ticket));
        if reply
            .as_ref()
            .is_err_and(|error| error.is::<wechat_protocol::AccountPersistenceFailed>())
        {
            self.client.stop()?;
        }
        reply.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::AccountLifecycle;

    fn fixture() -> (tempfile::TempDir, Arc<Core>) {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
        for account in ["one", "two"] {
            store.create_account(account).unwrap();
        }
        let core = Core::new(store, None).unwrap();
        // Equal protocol identities must still have separate Core account slots.
        for account in ["one", "two"] {
            core.save_state(account, &super::super::tests::state())
                .unwrap();
            core.store
                .put_runtime(account, "desired", b"connected")
                .unwrap();
            core.store
                .mark_validated_if_active(account, &core.ownership_generation)
                .unwrap();
            core.bind_call_authorization(account, &core.account_state(account).unwrap())
                .unwrap();
        }
        (directory, core)
    }

    fn persistence(core: &Core, account: &str) -> PersistAccount {
        PersistAccount {
            store: core.store.clone(),
            shared: Arc::downgrade(&core.shared),
            account: account.into(),
            epoch: core.store.runtime(account, "logout-epoch").unwrap(),
            desired: core.store.runtime(account, "desired").unwrap(),
        }
    }

    #[test]
    fn lookup_shares_one_owner_and_fencing_does_not_reopen_it_or_stop_another_account() {
        let (_directory, core) = fixture();
        let first = core
            .native_account("one", NativeOptions::default())
            .unwrap();
        let second = core
            .native_account("one", NativeOptions::default())
            .unwrap();
        let other = core
            .native_account("two", NativeOptions::default())
            .unwrap();
        first.stop().unwrap();
        assert_eq!(
            second.account_status().unwrap().lifecycle,
            AccountLifecycle::Stopped
        );
        assert_eq!(
            other.account_status().unwrap().lifecycle,
            AccountLifecycle::Active
        );
        core.fence_call_authority("one");
        assert!(core
            .native_account("one", NativeOptions::default())
            .is_err());
        assert!(core.account_upstream("one").is_err());
        assert_eq!(
            other.account_status().unwrap().lifecycle,
            AccountLifecycle::Active
        );
    }

    #[test]
    fn accepted_login_replaces_the_owner_without_reactivating_old_handles() {
        let (_directory, core) = fixture();
        let old = core
            .native_account("one", NativeOptions::default())
            .unwrap();
        core.logout_local("one").unwrap();
        let epoch = core.store.runtime("one", "logout-epoch").unwrap().unwrap();
        let mut replacement = super::super::tests::state();
        replacement.request_key[0] ^= 1;
        core.install_login_state("one", &replacement, Some(&epoch))
            .unwrap();
        let current = core
            .native_account("one", NativeOptions::default())
            .unwrap();
        assert_eq!(
            old.account_status().unwrap().lifecycle,
            AccountLifecycle::Stopped
        );
        assert_eq!(
            current.account_status().unwrap().lifecycle,
            AccountLifecycle::Active
        );
        assert_eq!(
            current.export_account_state().unwrap().request_key,
            replacement.request_key
        );
        assert_ne!(
            old.export_account_state().unwrap().request_key,
            replacement.request_key
        );
    }

    #[test]
    fn persistence_uses_the_exact_previous_state_and_rejects_stale_updates() {
        let (_directory, core) = fixture();
        let persistence = persistence(&core, "one");
        let initial = core.account_state("one").unwrap();
        let mut first = initial.clone();
        first.cookie = vec![1];
        persistence.persist(&initial, &first).unwrap();
        let mut stale = initial.clone();
        stale.cookie = vec![9];
        assert!(persistence.persist(&initial, &stale).is_err());
        assert_eq!(core.account_state("one").unwrap().cookie, vec![1]);
        let mut next = first.clone();
        next.cookie = vec![2];
        persistence.persist(&first, &next).unwrap();
        assert_eq!(core.account_state("one").unwrap().cookie, vec![2]);
    }

    #[test]
    fn persistence_failure_after_logout_or_mode_change_cannot_publish_a_cookie() {
        for logout in [false, true] {
            let (_directory, core) = fixture();
            let persistence = persistence(&core, "one");
            let initial = core.account_state("one").unwrap();
            let before = core.store.runtime("one", "account-state").unwrap();
            if logout {
                core.logout_local("one").unwrap();
            } else {
                core.disconnect("one").unwrap();
            }
            let mut returned = initial.clone();
            returned.cookie = vec![8];
            assert!(persistence.persist(&initial, &returned).is_err());
            assert_eq!(core.store.runtime("one", "account-state").unwrap(), before);
        }
    }

    #[test]
    fn projection_acknowledgement_cannot_replace_owned_credentials_or_hide_external_storage_changes(
    ) {
        let (_directory, core) = fixture();
        let client = core
            .native_account("one", NativeOptions::default())
            .unwrap();
        let initial = client.export_account_state().unwrap();
        let mut fabricated = initial.clone();
        fabricated.request_key[0] ^= 1;
        assert!(core.persisted_native_state("one", &fabricated).is_err());
        let mut changed = initial.clone();
        changed.cookie = vec![3];
        persistence(&core, "one")
            .persist(&initial, &changed)
            .unwrap();
        assert!(core.persisted_native_state("one", &initial).is_err());
        assert!(client.export_account_state().unwrap().cookie.is_empty());
        assert_eq!(core.state_unfenced("one").unwrap().cookie, vec![3]);
    }

    #[test]
    fn a_verified_operation_receipt_survives_later_account_inhibition() {
        let (_directory, core) = fixture();
        let client = core
            .native_account("one", NativeOptions::default())
            .unwrap();
        let mut snapshot = client.export_account_state().unwrap();
        let stop = client.clone();
        let receipt = mirror(&client, &mut snapshot, async |_| {
            // The operation has decoded a verified reply; inhibition wins the
            // later account update without erasing this independent receipt.
            stop.stop()?;
            Ok("synthetic-accepted-receipt")
        })
        .unwrap();
        assert_eq!(receipt, "synthetic-accepted-receipt");
        assert!(core.persisted_native_state("one", &snapshot).is_err());
        assert_eq!(client.account_status().unwrap().in_flight, 0);
    }

    #[test]
    fn native_shutdown_revokes_media_authority_and_online_status_for_its_account() {
        let (_directory, core) = fixture();
        let client = core
            .native_account("one", NativeOptions::default())
            .unwrap();
        let media = core.call_authority("one").unwrap();
        assert!(media.current());
        assert_eq!(core.account_status("one").unwrap()["authenticated"], true);
        client.stop().unwrap();
        assert!(!media.current());
        assert_eq!(core.account_status("one").unwrap()["authenticated"], false);
        assert_eq!(core.account_status("two").unwrap()["authenticated"], true);
    }

    #[tokio::test]
    async fn cancelled_native_logout_commits_local_inhibition_before_any_submission() {
        let (_directory, core) = fixture();
        let client = core
            .native_account("one", NativeOptions::default())
            .unwrap();
        let guard = core.lock_account("one").await.unwrap();
        let operation = core
            .logout("one", "cancel-before-native-handoff")
            .await
            .unwrap();
        assert!(core.store.runtime("one", "logged-out").unwrap().is_some());
        assert_eq!(
            client.account_status().unwrap().lifecycle,
            AccountLifecycle::Stopped
        );
        core.cancel_operation("one", &operation.id).unwrap();
        drop(guard);
        for _ in 0..100 {
            let current = core.store.operation("one", &operation.id).unwrap();
            if current.state == "succeeded" {
                assert_eq!(current.result["remoteOutcome"], "not_attempted");
                assert_eq!(current.result["reason"], "cancelled_before_submission");
                assert_eq!(client.account_status().unwrap().in_flight, 0);
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("cancelled native logout did not finish");
    }

    #[test]
    fn channels_ticket_refresh_classifier_and_flow_handle_reuse_refresh_and_terminal_errors() {
        use wechat_protocol::{AccountPersistenceFailed, ChannelsMedia, Service, ServiceRejected};

        let sample_media = || {
            ChannelsMedia::for_tests(
                "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=k",
                "&token=t",
                7,
                Some(1024),
            )
        };

        // Classifier: ticket/auth rejections refresh; persistence/fence/post errors do not.
        assert!(should_refresh_channels_ticket(&anyhow::Error::new(
            ServiceRejected::new(Service::Channels, -1)
        )));
        assert!(should_refresh_channels_ticket(&anyhow::Error::new(
            ServiceRejected::new(Service::ChannelsDetail, -100)
        )));
        assert!(should_refresh_channels_ticket(&anyhow::Error::new(
            ServiceRejected::new(Service::NativeEnvelope, -13)
        )));
        assert!(!should_refresh_channels_ticket(&anyhow::Error::new(
            ServiceRejected::new(Service::Sync, -1)
        )));
        assert!(!should_refresh_channels_ticket(&anyhow::Error::new(
            AccountPersistenceFailed
        )));
        assert!(!should_refresh_channels_ticket(&anyhow::anyhow!(
            wechat_error::codes::SESSION_SUPERSEDED
        )));
        assert!(!should_refresh_channels_ticket(&anyhow::anyhow!(
            wechat_error::codes::CHANNELS_POST_UNAVAILABLE
        )));
        assert!(!should_refresh_channels_ticket(&anyhow::anyhow!(
            wechat_error::codes::CHANNELS_UNSUPPORTED_MEDIA
        )));
        assert!(!should_refresh_channels_ticket(&anyhow::anyhow!(
            "transient transport timeout"
        )));

        // 1. Valid cached ticket is reused without fetching a new ticket (`refreshed == false`).
        let mut ticket = Some("cached-t1");
        let mut ticket_fetches = 0usize;
        let (_, refreshed) = resolve_channels_media_flow(
            &mut (),
            &mut ticket,
            "page-1",
            |_, t, _| {
                assert_eq!(*t, "cached-t1");
                Ok(sample_media())
            },
            |_| {
                ticket_fetches += 1;
                Ok("fresh-t2")
            },
            &mut || Ok(()),
        )
        .unwrap();
        assert!(!refreshed);
        assert_eq!(ticket_fetches, 0);
        assert_eq!(ticket, Some("cached-t1"));

        // 2. Rejected cached ticket refreshes exactly once (`refreshed == true`).
        let mut ticket = Some("stale-t1");
        let mut ticket_fetches = 0usize;
        let (_, refreshed) = resolve_channels_media_flow(
            &mut (),
            &mut ticket,
            "page-2",
            |_, t, _| {
                if *t == "stale-t1" {
                    Err(anyhow::Error::new(ServiceRejected::new(
                        Service::ChannelsDetail,
                        -1,
                    )))
                } else {
                    assert_eq!(*t, "fresh-t2");
                    Ok(sample_media())
                }
            },
            |_| {
                ticket_fetches += 1;
                Ok("fresh-t2")
            },
            &mut || Ok(()),
        )
        .unwrap();
        assert!(refreshed);
        assert_eq!(ticket_fetches, 1);
        assert_eq!(ticket, Some("fresh-t2"));

        // 3. Terminal post/fence/persistence errors propagate without refreshing or evicting ticket.
        for make_err in [
            || anyhow::anyhow!(wechat_error::codes::CHANNELS_POST_UNAVAILABLE),
            || anyhow::anyhow!(wechat_error::codes::SESSION_SUPERSEDED),
            || anyhow::Error::new(AccountPersistenceFailed),
        ] {
            let mut ticket = Some("good-t1");
            let mut ticket_fetches = 0usize;
            let err = resolve_channels_media_flow(
                &mut (),
                &mut ticket,
                "page-3",
                |_, _, _| Err(make_err()),
                |_| {
                    ticket_fetches += 1;
                    Ok("unused")
                },
                &mut || Ok(()),
            )
            .unwrap_err();
            assert_eq!(ticket_fetches, 0, "must not refresh on {err:#}");
            assert_eq!(ticket, Some("good-t1"), "must keep valid ticket on {err:#}");
        }
    }
}
