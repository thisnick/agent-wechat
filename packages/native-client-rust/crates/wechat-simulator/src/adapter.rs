use crate::contract::*;
use anyhow::{bail, ensure, Context, Result};
use serde::de::DeserializeOwned;
use std::{
    io::Read,
    net::SocketAddr,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use wechat_core::moments_upstream::{MomentsReply, MomentsRequest};
use wechat_core::upstream::{LoginChallenge, PushConnection, Upstream, UpstreamKind};
use wechat_protocol::{
    favorites, moments,
    push::{Notification, FAVORITES_NOTIFY_COMMAND, SYNC_NOTIFY_COMMAND},
    wire::{Heartbeat, SyncBatch, TextSendResult},
    AccountState, DeviceProfile, LoginStatus, NativeOptions,
};

#[path = "media_adapter.rs"]
mod media;

const LOGIN_POLL_WINDOW: Duration = Duration::from_secs(2);
const LOGIN_POLL_STEP: Duration = Duration::from_millis(50);

/// Process-wide blocking HTTP client for loopback simulator RPCs.
///
/// Built off any Tokio runtime thread so `reqwest::blocking` never inherits or
/// tears down a caller's async context, and avoids spawning a fresh runtime
/// thread per RPC. Idle pooling is disabled so local simulator restarts on the
/// same loopback port never hit a stale keep-alive socket.
fn rpc_client() -> Result<&'static reqwest::blocking::Client> {
    static CLIENT: OnceLock<std::result::Result<reqwest::blocking::Client, String>> =
        OnceLock::new();
    let cached = CLIENT.get_or_init(|| {
        std::thread::spawn(|| {
            reqwest::blocking::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .pool_max_idle_per_host(0)
                .connect_timeout(Duration::from_secs(2))
                .timeout(Duration::from_secs(5))
                .build()
                .map_err(|error| error.to_string())
        })
        .join()
        .map_err(|_| "simulator_client_init_panicked".to_owned())?
    });
    cached
        .as_ref()
        .map_err(|error| anyhow::anyhow!("simulator_client_unavailable: {error}"))
}

#[derive(Clone)]
pub struct SimulatorUpstream {
    address: SocketAddr,
    token: Arc<String>,
}
impl SimulatorUpstream {
    pub fn new(address: SocketAddr, token: String) -> Result<Self> {
        ensure!(
            address.ip().is_loopback() && address.port() != 0,
            "simulator_requires_loopback"
        );
        ensure!(
            token.len() >= 32 && token.len() <= 256 && !token.chars().any(char::is_control),
            "invalid_simulator_token"
        );
        Ok(Self {
            address,
            token: Arc::new(token),
        })
    }
    fn rpc<T: DeserializeOwned>(&self, request: &Request) -> Result<T> {
        // Numeric loopback only: do not send local simulator credentials to a proxy,
        // follow redirects or resolve an externally supplied hostname.
        let response = rpc_client()?
            .post(format!("http://{}/rpc", self.address))
            .bearer_auth(self.token.as_str())
            .json(request)
            .send()?;
        let status = response.status();
        let mut bytes = Vec::new();
        response
            .take(MAX_MEDIA_BODY as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_MEDIA_BODY,
            "simulator_response_too_large"
        );
        if !status.is_success() {
            let value: serde_json::Value = serde_json::from_slice(&bytes)?;
            let code = value["error"]
                .as_str()
                .unwrap_or("simulator_request_failed");
            if code == "auth_required" {
                return Err(wechat_protocol::ServiceRejected::new(
                    wechat_protocol::Service::Heartbeat,
                    wechat_protocol::ServiceRejected::SESSION_REJECTED,
                )
                .into());
            }
            // Report a scripted saved-device refusal the way the native client
            // does, so the hub handles it as it would WeChat's.
            if code == SAVED_LOGIN_REFUSED {
                if let Some(service_code) = value["serviceCode"]
                    .as_i64()
                    .and_then(|c| i32::try_from(c).ok())
                {
                    return Err(wechat_protocol::ServiceRejected::new(
                        wechat_protocol::Service::SavedDeviceLogin,
                        service_code,
                    )
                    .into());
                }
            }
            bail!("simulator_request_failed: {code}");
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
    fn session(&self, state: &AccountState) -> Result<Session> {
        self.validate_state(state)?;
        Ok(Session {
            account: state
                .own_username
                .strip_prefix("sim_")
                .context("invalid_simulator_identity")?
                .into(),
            generation: u64::from_le_bytes(state.cookie.as_slice().try_into()?),
        })
    }
    fn challenge(&self, request: Request) -> Result<Box<dyn LoginChallenge>> {
        let challenge = self.rpc(&request)?;
        Ok(Box::new(SimulatorChallenge {
            upstream: self.clone(),
            challenge,
        }))
    }
}
fn reply_service_code(reply: &SendReply) -> i32 {
    if reply.accepted {
        0
    } else if reply.service_code != 0 {
        reply.service_code
    } else {
        -1
    }
}

impl Upstream for SimulatorUpstream {
    fn group_mutation_raw(
        &self,
        state: &mut AccountState,
        request: &wechat_protocol::GroupRpc,
    ) -> Result<Vec<u8>> {
        self.rpc(&Request::GroupMutation {
            session: self.session(state)?,
            request: request.clone(),
        })
    }
    fn contact_rpc_raw(
        &self,
        state: &mut AccountState,
        request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        self.rpc(&Request::ContactMutation {
            session: self.session(state)?,
            request: request.clone(),
        })
    }
    fn raw_authenticated_rpc_guarded(
        &self,
        state: &mut AccountState,
        request: wechat_protocol::RawRpcRequest,
        before_submit: wechat_core::upstream::TextSendGuard,
    ) -> Result<wechat_protocol::RawRpcReply> {
        request
            .validate()
            .map_err(|err| err.context(wechat_protocol::NativeRequestNotSubmitted))?;
        let body = if let Some(scene) = request.prepend_base_request_scene() {
            let base = wechat_protocol::wire::base_request(&state.device, state.uin, scene)
                .map_err(|err| err.context(wechat_protocol::NativeRequestNotSubmitted))?;
            let prefix =
                wechat_protocol::protobuf::message(&[wechat_protocol::protobuf::bytes(1, &base)])
                    .map_err(|err| err.context(wechat_protocol::NativeRequestNotSubmitted))?;
            let mut combined = Vec::with_capacity(prefix.len() + request.body().len());
            combined.extend_from_slice(&prefix);
            combined.extend_from_slice(request.body());
            combined
        } else {
            request.body().to_vec()
        };
        let session = self
            .session(state)
            .map_err(|err| err.context(wechat_protocol::NativeRequestNotSubmitted))?;
        before_submit().map_err(|err| err.context(wechat_protocol::NativeRequestNotSubmitted))?;
        let response: RawRpcSimResponse = self.rpc(&Request::RawRpc {
            session,
            cgi: request.cgi(),
            path: request.path().to_owned(),
            body,
        })?;
        if response.drop_after_submit {
            bail!("simulator_raw_rpc_dropped");
        }
        if let Some(code) = response.envelope_error {
            return Err(wechat_protocol::ServiceRejected::new(
                wechat_protocol::Service::NativeEnvelope,
                code,
            )
            .into());
        }
        if response.body.len() > request.max_reply_bytes() {
            return Err(anyhow::Error::new(wechat_protocol::RawRpcReplyTooLarge));
        }
        Ok(wechat_protocol::RawRpcReply::new(
            response.body,
            response.cookie_updated,
        ))
    }
    fn group_pin_change_raw(
        &self,
        state: &mut AccountState,
        room: &str,
        change: &wechat_protocol::GroupPinChange,
    ) -> Result<Vec<u8>> {
        self.rpc(&Request::GroupPinChange {
            session: self.session(state)?,
            room: room.into(),
            change: change.clone(),
        })
    }
    fn group_qr_code_raw(&self, state: &mut AccountState, room: &str) -> Result<Vec<u8>> {
        self.rpc(&Request::GroupQrCode {
            session: self.session(state)?,
            room: room.into(),
        })
    }
    fn own_profile_raw(&self, state: &mut AccountState) -> Result<Vec<u8>> {
        self.rpc(&Request::OwnProfile {
            session: self.session(state)?,
        })
    }
    fn own_profile_oplog_raw(
        &self,
        state: &mut AccountState,
        ops: &[wechat_protocol::own_profile::OwnProfileOplog],
    ) -> Result<Vec<u8>> {
        self.rpc(&Request::OwnProfileOplog {
            session: self.session(state)?,
            ops: ops.to_vec(),
        })
    }
    fn upload_own_avatar(
        &self,
        state: &mut AccountState,
        jpeg_bytes: &[u8],
    ) -> Result<wechat_protocol::own_profile::UploadedAvatar> {
        self.rpc(&Request::UploadOwnAvatar {
            session: self.session(state)?,
            jpeg_bytes: jpeg_bytes.to_vec(),
        })
    }
    fn own_qr_code_raw(
        &self,
        state: &mut AccountState,
        style: wechat_protocol::own_profile::OwnQrCodeStyle,
        reset: bool,
        _current_url: Option<&str>,
    ) -> Result<Vec<u8>> {
        self.rpc(&Request::OwnQrCode {
            session: self.session(state)?,
            style,
            reset,
        })
    }
    fn download_own_cover(&self, state: &mut AccountState, _url: &str) -> Result<Vec<u8>> {
        self.rpc(&Request::DownloadOwnCover {
            session: self.session(state)?,
        })
    }
    fn upload_own_cover(
        &self,
        state: &mut AccountState,
        prepared: &wechat_core::PreparedMomentsCover,
        _offset: i32,
    ) -> Result<u64> {
        self.rpc(&Request::UploadOwnCover {
            session: self.session(state)?,
            cover_bytes: prepared.thumb.bytes.clone(),
        })
    }
    fn fetch_text_status_icons(
        &self,
        state: &mut AccountState,
        _active_at: Option<u32>,
    ) -> Result<wechat_protocol::text_status::TextStatusIconCatalog> {
        self.rpc(&Request::TextStatusIcons {
            session: self.session(state)?,
        })
    }
    fn fetch_text_status_histories(
        &self,
        state: &mut AccountState,
        limit: u32,
    ) -> Result<Vec<wechat_protocol::text_status::TextStatusEntry>> {
        self.rpc(&Request::TextStatusHistories {
            session: self.session(state)?,
            limit,
        })
    }
    fn publish_text_status(
        &self,
        state: &mut AccountState,
        input: &wechat_protocol::text_status::PublishTextStatusInput,
    ) -> Result<wechat_protocol::text_status::TextStatusEntry> {
        self.rpc(&Request::PublishTextStatus {
            session: self.session(state)?,
            input: input.clone(),
        })
    }
    fn clear_text_status(&self, state: &mut AccountState, status_id: &str) -> Result<()> {
        self.rpc(&Request::ClearTextStatus {
            session: self.session(state)?,
            status_id: status_id.into(),
        })
    }
    fn group_detail_raw(&self, state: &mut AccountState, room: &str) -> Result<Vec<u8>> {
        self.rpc(&Request::GroupDetail {
            session: self.session(state)?,
            room: room.into(),
        })
    }
    fn lookup_room_raw(
        &self,
        state: &mut AccountState,
        room: &str,
        _version: u32,
    ) -> Result<Vec<u8>> {
        self.rpc(&Request::Room {
            session: self.session(state)?,
            room: room.into(),
        })
    }
    fn lookup_room_receipt(
        &self,
        state: &mut AccountState,
        room: &str,
        version: u32,
    ) -> Result<wechat_protocol::MetadataReply<wechat_protocol::RoomRoster>> {
        let raw = self.lookup_room_raw(state, room, version)?;
        Ok(wechat_protocol::MetadataReply {
            value: wechat_protocol::wire::decode_room(&raw, room)?,
            raw,
        })
    }
    fn notify_read(
        &self,
        state: &mut AccountState,
        notification: &wechat_protocol::SessionReadNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        let _: serde_json::Value = self.rpc(&Request::Read {
            session: self.session(state)?,
            notification: notification.clone(),
        })?;
        Ok(wechat_protocol::SessionReadReply {
            accepted: true,
            service_code: 0,
        })
    }
    fn sync_typing_tickets(
        &self,
        state: &mut AccountState,
        synckey: u64,
        scene: u32,
    ) -> Result<wechat_protocol::typing::TypingTicketSyncReply> {
        self.rpc(&Request::SyncTypingTickets {
            session: self.session(state)?,
            synckey,
            scene,
        })
    }
    fn send_typing_direct(
        &self,
        state: &mut AccountState,
        status: wechat_protocol::typing::TypingStatus,
        receiver: &str,
        _ticket: &[u8],
    ) -> Result<()> {
        let _: serde_json::Value = self.rpc(&Request::SendTyping {
            session: self.session(state)?,
            receiver: receiver.to_owned(),
            status,
        })?;
        Ok(())
    }
    fn notify_session_mark(
        &self,
        state: &mut AccountState,
        notification: &wechat_protocol::SessionMarkNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        let _: serde_json::Value = self.rpc(&Request::SessionMark {
            session: self.session(state)?,
            notification: notification.clone(),
        })?;
        Ok(wechat_protocol::SessionReadReply {
            accepted: true,
            service_code: 0,
        })
    }
    fn notify_moment_notices_read(
        &self,
        state: &mut AccountState,
        notification: &wechat_protocol::MomentNoticesReadNotification,
    ) -> Result<wechat_protocol::SessionReadReply> {
        let _: serde_json::Value = self.rpc(&Request::MomentNoticesRead {
            session: self.session(state)?,
            notification: notification.clone(),
        })?;
        Ok(wechat_protocol::SessionReadReply {
            accepted: true,
            service_code: 0,
        })
    }
    fn lookup_contacts_raw(&self, state: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        self.rpc(&Request::Contacts {
            session: self.session(state)?,
            ids: ids.to_vec(),
        })
    }
    fn lookup_openim_contact_raw(
        &self,
        state: &mut AccountState,
        username: &str,
        _room: Option<&str>,
        _ticket: Option<&str>,
    ) -> Result<Vec<u8>> {
        self.rpc(&Request::OpenImContact {
            session: self.session(state)?,
            username: username.into(),
        })
    }
    fn download_avatar(&self, state: &mut AccountState, source: &str) -> Result<Vec<u8>> {
        let username_with_query = source
            .strip_prefix("agentwechat-simulator://avatar/")
            .context("unsupported_simulator_avatar")?;
        let username = username_with_query
            .split('?')
            .next()
            .unwrap_or(username_with_query);
        self.rpc(&Request::Avatar {
            session: self.session(state)?,
            username: username.into(),
        })
    }
    fn download_contact_remark_image(
        &self,
        state: &mut AccountState,
        address: &str,
    ) -> Result<Vec<u8>> {
        let username = address
            .strip_prefix(crate::contract::REMARK_IMAGE_ADDRESS)
            .and_then(|rest| rest.split('?').next())
            .context("unsupported_simulator_operation")?;
        self.rpc(&Request::ContactRemarkImage {
            session: self.session(state)?,
            username: username.into(),
        })
    }
    fn media_transport_route(
        &self,
        state: &mut AccountState,
        route: Option<wechat_protocol::media::LargeCdnRoute>,
    ) -> Result<Box<dyn wechat_core::upstream::media::MediaTransport>> {
        ensure!(route.is_none(), "unsupported_simulator_operation");
        Ok(Box::new(media::SimulatorMedia::new(
            self.clone(),
            self.session(state)?,
        )))
    }
    fn submit_media(
        &self,
        state: &mut AccountState,
        input: wechat_core::upstream::media::MediaSubmission<'_>,
    ) -> Result<wechat_protocol::media_send::MediaSendResult> {
        media::submit(self, self.session(state)?, input)
    }
    fn download_voice(
        &self,
        state: &mut AccountState,
        server_id: u64,
        length: u32,
        offset: u32,
    ) -> Result<wechat_protocol::wire::VoiceChunk> {
        media::voice(self, self.session(state)?, server_id, length, offset)
    }
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Simulator
    }
    fn answers_moments(&self) -> bool {
        true
    }
    fn answers_openim(&self) -> bool {
        true
    }
    fn answers_favorites(&self) -> bool {
        true
    }
    fn favorites_info(&self, state: &mut AccountState) -> Result<favorites::FavoritesInfo> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::Info,
        })
    }
    fn favorites_sync_page(
        &self,
        state: &mut AccountState,
        selector: favorites::FavoriteSyncSelector,
        key: &[u8],
        scene: favorites::FavoriteSyncScene,
    ) -> Result<favorites::FavoriteSyncPage> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::SyncPage {
                selector,
                key: key.to_vec(),
                scene,
            },
        })
    }
    fn favorites_batch_get(
        &self,
        state: &mut AccountState,
        ids: &[u32],
    ) -> Result<favorites::FavoriteBatch> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::BatchGet { ids: ids.to_vec() },
        })
    }
    fn favorites_delete(
        &self,
        state: &mut AccountState,
        ids: &[u32],
    ) -> Result<favorites::FavoriteChangeReply> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::Delete { ids: ids.to_vec() },
        })
    }
    fn favorites_bind_tags(
        &self,
        state: &mut AccountState,
        bindings: &[favorites::FavoriteTagBinding],
    ) -> Result<favorites::FavoriteChangeReply> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::BindTags {
                bindings: bindings.to_vec(),
            },
        })
    }
    fn favorites_rename_tags(
        &self,
        state: &mut AccountState,
        renames: &[favorites::FavoriteTagRename],
    ) -> Result<favorites::FavoriteChangeReply> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::RenameTags {
                renames: renames.to_vec(),
            },
        })
    }
    fn favorites_delete_tags(
        &self,
        state: &mut AccountState,
        ids: &[u32],
    ) -> Result<favorites::FavoriteChangeReply> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::DeleteTags { ids: ids.to_vec() },
        })
    }
    fn favorites_star(
        &self,
        state: &mut AccountState,
        id: u32,
        starred: bool,
    ) -> Result<favorites::FavoriteChangeReply> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::Star { id, starred },
        })
    }
    fn favorites_add(
        &self,
        state: &mut AccountState,
        request: &favorites::FavoriteAddRequest,
    ) -> Result<favorites::FavoriteAddReply> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::Add {
                request: request.clone(),
            },
        })
    }
    fn favorites_check_fast_upload(
        &self,
        state: &mut AccountState,
        checks: &[favorites::FavoriteFastUploadCheck],
    ) -> Result<Vec<favorites::FavoriteFastUploadResult>> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::CheckFastUpload {
                checks: checks.to_vec(),
            },
        })
    }
    fn favorites_upload(
        &self,
        state: &mut AccountState,
        prepared: &favorites::PreparedFavoriteSource,
    ) -> Result<favorites::FavoriteCdnFile> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::Upload {
                file_type: prepared.file_type,
                file_key: prepared.file_key.clone(),
                aes_key_hex: prepared.key_hex(),
                digest: prepared.digest.clone(),
            },
        })
    }
    fn favorites_touch(
        &self,
        state: &mut AccountState,
        id: u32,
        update_time: u32,
    ) -> Result<favorites::FavoriteTouchReply> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::Touch { id, update_time },
        })
    }
    fn favorites_edit(
        &self,
        state: &mut AccountState,
        id: u32,
        xml: &str,
    ) -> Result<favorites::FavoriteEditReply> {
        self.rpc(&Request::Favorites {
            session: self.session(state)?,
            request: FavoritesRpc::Edit {
                id,
                xml: xml.to_owned(),
            },
        })
    }
    /// The sync, one post, likes, comments, unlikes and comment deletions,
    /// publishing and deleting the account's own posts, and feed and album
    /// pages; the Moments CDN (upload routes and uploads) is not simulated.
    /// Each reply is decoded as the native client decodes it.
    fn moments(&self, state: &mut AccountState, request: &MomentsRequest) -> Result<MomentsReply> {
        let session = self.session(state)?;
        let rpc = match request {
            MomentsRequest::Sync(key) => MomentsRpc::Sync { key: key.clone() },
            MomentsRequest::ObjectDetail(id) => MomentsRpc::Post { id: *id },
            MomentsRequest::Comment(comment) => MomentsRpc::Comment {
                id: comment.id,
                client_id: comment.client_id.clone(),
                text: (comment.kind == moments::CommentKind::Comment)
                    .then(|| comment.content.clone()),
                reply_comment_id: comment.reply.as_ref().map(|r| r.comment_id),
                reply_username: comment.reply.as_ref().map(|r| r.username.clone()),
            },
            MomentsRequest::ObjectOp(id, moments::ObjectOp::Delete) => {
                MomentsRpc::DeletePost { id: *id }
            }
            MomentsRequest::ObjectOp(id, op) => MomentsRpc::ObjectOp {
                id: *id,
                comment: match op {
                    moments::ObjectOp::Unlike => None,
                    moments::ObjectOp::DeleteComment { comment_id } => Some(*comment_id),
                    _ => bail!(wechat_error::codes::UNSUPPORTED_SIMULATOR_OPERATION),
                },
            },
            MomentsRequest::Pin(id, pinned) => MomentsRpc::Pin {
                id: *id,
                pinned: *pinned,
            },
            MomentsRequest::PinnedPosts(username, _) => MomentsRpc::PinnedPosts {
                username: username.clone(),
            },
            MomentsRequest::Post(post) => MomentsRpc::Publish {
                client_id: post.client_id.clone(),
                create_time: post.object.create_time,
                // The `ObjectDesc` the native client sends for this post.
                xml: moments::post_timeline_object(&post.object, &post.visibility)?,
            },
            MomentsRequest::Timeline(read) => MomentsRpc::Feed {
                max_id: read.max_id,
            },
            MomentsRequest::UserPage(read) => MomentsRpc::Album {
                username: read.username.clone(),
                max_id: read.max_id,
            },
            MomentsRequest::CdnRoutes => {
                bail!(wechat_error::codes::UNSUPPORTED_SIMULATOR_OPERATION)
            }
        };
        let raw: Vec<u8> = self.rpc(&Request::Moments {
            session,
            request: rpc,
        })?;
        Ok(match request {
            MomentsRequest::Sync(_) => MomentsReply::Sync(moments::decode_sync(&raw)?),
            MomentsRequest::ObjectDetail(id) => {
                MomentsReply::ObjectDetail(moments::decode_object_detail(&raw, *id)?.map(Box::new))
            }
            MomentsRequest::Comment(comment) => {
                MomentsReply::Comment(moments::decode_comment(&raw, comment.id)?.map(Box::new))
            }
            MomentsRequest::Post(_) => MomentsReply::Posted(Box::new(moments::decode_post(&raw)?)),
            MomentsRequest::Timeline(_) => MomentsReply::Timeline(moments::decode_timeline(&raw)?),
            MomentsRequest::UserPage(_) => MomentsReply::UserPage(
                moments::decode_user_page(&raw)?,
                moments::decode_user_page_pinned(&raw)?,
            ),
            MomentsRequest::Pin(..) => {
                moments::decode_pin(&raw)?;
                MomentsReply::Pinned
            }
            MomentsRequest::PinnedPosts(..) => {
                MomentsReply::PinnedPosts(moments::decode_pinned(&raw)?)
            }
            MomentsRequest::ObjectOp(..) | MomentsRequest::CdnRoutes => {
                moments::decode_object_op(&raw)?;
                MomentsReply::ObjectOp
            }
        })
    }
    fn mini_program_info(
        &self,
        state: &mut AccountState,
        app_id: &str,
    ) -> Result<wechat_protocol::miniprogram::MiniProgramInfo> {
        self.validate_state(state)?;
        crate::miniprogram_fixture::info(app_id)
    }
    fn sync_official_account_attributes(
        &self,
        state: &mut AccountState,
        username: &str,
        last_attr_version: &[u8],
    ) -> Result<wechat_protocol::official_accounts::BizAttrSyncReply> {
        self.rpc(&Request::SyncOfficialAccountAttributes {
            session: self.session(state)?,
            username: username.to_owned(),
            last_attr_version: last_attr_version.to_vec(),
        })
    }
    fn official_account_notices(
        &self,
        state: &mut AccountState,
        username: &str,
        action: wechat_protocol::official_accounts::SubscribeMsgReadAction,
    ) -> Result<wechat_protocol::official_accounts::SubscribeMsgReply> {
        self.rpc(&Request::OfficialAccountNotices {
            session: self.session(state)?,
            username: username.to_owned(),
            action,
        })
    }
    fn mini_program_package_link(
        &self,
        state: &mut AccountState,
        app_id: &str,
        version: u32,
        md5: &str,
    ) -> Result<wechat_protocol::miniprogram::MiniProgramPackageLink> {
        self.validate_state(state)?;
        crate::miniprogram_fixture::package_link(app_id, version, md5)
    }
    fn translate_texts(
        &self,
        state: &mut AccountState,
        items: &[wechat_protocol::msg_translate::TranslateTextInput],
        target_lang: &str,
    ) -> Result<wechat_protocol::msg_translate::TranslateReply> {
        self.validate_state(state)?;
        crate::message_reading_fixture::translate_texts(items, target_lang)
    }
    fn detect_text_language(
        &self,
        state: &mut AccountState,
        text: &str,
    ) -> Result<wechat_protocol::msg_translate::TextLangDetectReply> {
        self.validate_state(state)?;
        crate::message_reading_fixture::detect_text_language(text)
    }
    fn check_voice_trans(
        &self,
        state: &mut AccountState,
        input: &wechat_protocol::voice_trans::VoiceTransInput,
    ) -> Result<wechat_protocol::voice_trans::CheckVoiceReply> {
        self.validate_state(state)?;
        crate::message_reading_fixture::check_voice_trans(input)
    }
    fn upload_voice_for_trans(
        &self,
        state: &mut AccountState,
        input: &wechat_protocol::voice_trans::VoiceTransInput,
        start: u32,
        len: u32,
    ) -> Result<wechat_protocol::voice_trans::UploadVoiceTransReply> {
        self.validate_state(state)?;
        crate::message_reading_fixture::upload_voice_for_trans(input, start, len)
    }
    fn get_voice_trans_result(
        &self,
        state: &mut AccountState,
        voice_id: &str,
    ) -> Result<wechat_protocol::voice_trans::VoiceTransResult> {
        self.validate_state(state)?;
        crate::message_reading_fixture::get_voice_trans_result(voice_id)
    }
    /// Only the synthetic article pages and Mini Program package are served: no request
    /// leaves the process.
    fn public_media_http(&self) -> Option<Arc<dyn wechat_protocol::transport::HttpTransport>> {
        Some(Arc::new(crate::article_fixture::Pages))
    }
    fn resolve_web_a8key(
        &self,
        state: &mut AccountState,
        request: &wechat_protocol::webview_a8key::WebA8KeyRequest,
    ) -> Result<wechat_protocol::webview_a8key::WebA8KeyResponse> {
        self.validate_state(state)?;
        crate::article_fixture::authorize(request)
    }
    fn simulator_moment_media(
        &self,
        state: &mut AccountState,
        source: &wechat_protocol::moments::SnsMediaSource,
        variant: wechat_profile::MomentMediaVariant,
    ) -> Result<Option<Vec<u8>>> {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let encoded: String = self.rpc(&Request::Moments {
            session: self.session(state)?,
            request: MomentsRpc::Media {
                url: source.url.clone(),
                thumb: variant == wechat_profile::MomentMediaVariant::Thumb,
                video: variant == wechat_profile::MomentMediaVariant::Video,
            },
        })?;
        Ok(Some(STANDARD.decode(encoded)?))
    }
    fn download_sticker(
        &self,
        state: &mut AccountState,
        descriptor: &wechat_protocol::media::StickerDescriptor,
        progress: wechat_core::upstream::media::Progress<'_>,
    ) -> Result<(Vec<u8>, wechat_protocol::media::ImageInspection)> {
        media::sticker(self, self.session(state)?, descriptor, progress)
    }
    fn validate_state(&self, state: &AccountState) -> Result<()> {
        state.validate()?;
        ensure!(
            state.own_username.starts_with("sim_")
                && state.cookie.len() == 8
                && state.long_host == HOST
                && state.short_host == HOST,
            "invalid_simulator_identity"
        );
        Ok(())
    }
    fn start_qr_login(
        &self,
        account: &str,
        _options: NativeOptions,
        device: DeviceProfile,
        computer_name: &str,
        _key_info: &[u8],
    ) -> Result<Box<dyn LoginChallenge>> {
        self.challenge(Request::StartLogin {
            account: account.into(),
            device,
            computer_name: computer_name.into(),
            saved: false,
        })
    }
    fn start_saved_device_login(
        &self,
        account: &str,
        state: &AccountState,
        computer_name: &str,
    ) -> Result<Box<dyn LoginChallenge>> {
        let _: Heartbeat = self.rpc(&Request::Heartbeat {
            session: self.session(state)?,
            cursor: vec![],
        })?;
        self.challenge(Request::StartLogin {
            account: account.into(),
            device: state.device.clone(),
            computer_name: computer_name.into(),
            saved: true,
        })
    }
    fn logout(&self, state: &mut AccountState) -> Result<(bool, i32)> {
        let reply: SendReply = self.rpc(&Request::Logout {
            session: self.session(state)?,
        })?;
        Ok((reply.accepted, 0))
    }
    #[allow(clippy::too_many_arguments)]
    fn start_profile_saved_device_login(
        &self,
        _options: NativeOptions,
        device: &DeviceProfile,
        username: &str,
        _auto_auth_key: &[u8],
        cookie: &[u8],
        _key_info: &[u8],
        computer_name: &str,
    ) -> Result<Box<dyn LoginChallenge>> {
        let account = username
            .strip_prefix("sim_")
            .context("invalid_simulator_identity")?;
        let session = Session {
            account: account.into(),
            generation: u64::from_le_bytes(cookie.try_into()?),
        };
        let _: Heartbeat = self.rpc(&Request::Heartbeat {
            session,
            cursor: vec![],
        })?;
        self.challenge(Request::StartLogin {
            account: account.into(),
            device: device.clone(),
            computer_name: computer_name.into(),
            saved: true,
        })
    }
    fn renew_session(&self, state: &AccountState, _computer_name: &str) -> Result<AccountState> {
        self.heartbeat(&mut state.clone(), &[])?;
        Ok(state.clone())
    }
    fn heartbeat(&self, state: &mut AccountState, cursor: &[u8]) -> Result<Heartbeat> {
        self.rpc(&Request::Heartbeat {
            session: self.session(state)?,
            cursor: cursor.into(),
        })
    }
    fn sync(&self, state: &mut AccountState, cursor: &[u8]) -> Result<SyncBatch> {
        let mut batch: SyncBatch = self.rpc(&Request::Sync {
            session: self.session(state)?,
            cursor: cursor.into(),
        })?;
        // The native client merges the reply's key into the key it sent, which
        // keeps the Moments stream's key.
        batch.cursor = wechat_protocol::wire::apply_cursor(cursor, &batch.cursor, batch.code)?;
        Ok(batch)
    }
    fn send_text(
        &self,
        state: &mut AccountState,
        destination: &str,
        content: &str,
        created_at: u32,
        client_message_id: u32,
    ) -> Result<TextSendResult> {
        let reply: SendReply = self.rpc(&Request::SendText {
            session: self.session(state)?,
            destination: destination.into(),
            content: content.into(),
            created_at,
            client_id: client_message_id,
        })?;
        Ok(TextSendResult {
            accepted: reply.accepted,
            outer_code: 0,
            item_code: Some(reply_service_code(&reply)),
            server_message_id: reply.server_id,
            returned_destination_matches: true,
            returned_client_id_matches: true,
        })
    }
    fn send_text_with_source(
        &self,
        state: &mut AccountState,
        destination: &str,
        content: &str,
        created_at: u32,
        client_message_id: u32,
        source: &str,
    ) -> Result<TextSendResult> {
        let reply: SendReply = self.rpc(&Request::SendTextWithSource {
            session: self.session(state)?,
            destination: destination.into(),
            content: content.into(),
            created_at,
            client_id: client_message_id,
            source: source.into(),
        })?;
        Ok(TextSendResult {
            accepted: reply.accepted,
            outer_code: 0,
            item_code: Some(reply_service_code(&reply)),
            server_message_id: reply.server_id,
            returned_destination_matches: true,
            returned_client_id_matches: true,
        })
    }
    fn send_quote(
        &self,
        state: &mut AccountState,
        destination: &str,
        client_id: &str,
        created_at: u32,
        content: &str,
        source: Option<&str>,
    ) -> Result<wechat_protocol::media_send::MediaSendResult> {
        let parsed = client_id.parse::<u32>()?;
        ensure!(
            parsed > 0 && parsed.to_string() == client_id,
            "invalid_simulator_quote_client_id"
        );
        let reply: SendReply = self.rpc(&Request::SendQuote {
            session: self.session(state)?,
            destination: destination.into(),
            content: content.into(),
            created_at,
            client_id: parsed,
            source: source.map(str::to_owned),
        })?;
        Ok(wechat_protocol::media_send::MediaSendResult {
            status: if reply.accepted {
                wechat_protocol::media_send::SendStatus::ServerAccepted
            } else {
                wechat_protocol::media_send::SendStatus::Rejected
            },
            service_code: reply_service_code(&reply),
            server_message_id: reply.server_id,
            client_id_matches: Some(true),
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
    ) -> Result<TextSendResult> {
        let reply: SendReply = self.rpc(&Request::SendContactCard {
            session: self.session(state)?,
            destination: destination.into(),
            content: content.into(),
            msg_type,
            created_at,
            client_id: client_message_id,
        })?;
        Ok(TextSendResult {
            accepted: reply.accepted,
            outer_code: 0,
            item_code: Some(reply_service_code(&reply)),
            server_message_id: reply.server_id,
            returned_destination_matches: true,
            returned_client_id_matches: true,
        })
    }
    fn send_pat(
        &self,
        state: &mut AccountState,
        chat: &str,
        patted: &str,
        client_id: &str,
    ) -> Result<wechat_protocol::pat::SendPatResponse> {
        let reply: PatReply = self.rpc(&Request::SendPat {
            session: self.session(state)?,
            chat: chat.into(),
            patted: patted.into(),
            client_id: client_id.into(),
        })?;
        Ok(wechat_protocol::pat::SendPatResponse {
            service_code: if reply.accepted {
                0
            } else if reply.service_code != 0 {
                reply.service_code
            } else {
                -1
            },
            accepted: reply.accepted,
            sysmsg: reply.sysmsg,
            server_message_id: reply.server_id,
        })
    }
    fn receive_red_packet(
        &self,
        state: &mut AccountState,
        red_packet: &wechat_protocol::red_packets::RedPacketRef,
    ) -> Result<wechat_protocol::red_packets::RedPacketReceiveReply> {
        self.rpc(&Request::RedPacket {
            session: self.session(state)?,
            request: RedPacketRpc::Receive(red_packet.clone()),
        })
    }
    fn open_red_packet(
        &self,
        state: &mut AccountState,
        request: &wechat_protocol::red_packets::RedPacketOpenRequest,
    ) -> Result<wechat_protocol::red_packets::RedPacketOpenReply> {
        self.rpc(&Request::RedPacket {
            session: self.session(state)?,
            request: RedPacketRpc::Open(request.clone()),
        })
    }
    fn query_red_packet_detail(
        &self,
        state: &mut AccountState,
        request: &wechat_protocol::red_packets::RedPacketDetailRequest,
    ) -> Result<wechat_protocol::red_packets::RedPacketDetailReply> {
        self.rpc(&Request::RedPacket {
            session: self.session(state)?,
            request: RedPacketRpc::Detail(request.clone()),
        })
    }
    fn send_location(
        &self,
        state: &mut AccountState,
        destination: &str,
        content: &str,
        created_at: u32,
        client_message_id: u32,
    ) -> Result<TextSendResult> {
        let reply: SendReply = self.rpc(&Request::SendLocation {
            session: self.session(state)?,
            destination: destination.into(),
            content: content.into(),
            created_at,
            client_id: client_message_id,
        })?;
        Ok(TextSendResult {
            accepted: reply.accepted,
            outer_code: 0,
            item_code: Some(reply_service_code(&reply)),
            server_message_id: reply.server_id,
            returned_destination_matches: true,
            returned_client_id_matches: true,
        })
    }
    fn send_app_msg(
        &self,
        state: &mut AccountState,
        params: &wechat_protocol::forward::AppMsgSendParams,
    ) -> Result<wechat_protocol::media_send::MediaSendResult> {
        let reply: SendReply = self.rpc(&Request::SendAppMsg {
            session: self.session(state)?,
            destination: params.destination.clone(),
            client_id: params.client_id.clone(),
            created_at: params.created_at,
            subtype: params.subtype,
            content: params.content_xml.clone(),
        })?;
        Ok(wechat_protocol::media_send::MediaSendResult {
            status: if reply.accepted {
                wechat_protocol::media_send::SendStatus::ServerAccepted
            } else {
                wechat_protocol::media_send::SendStatus::Rejected
            },
            service_code: reply_service_code(&reply),
            server_message_id: reply.server_id,
            client_id_matches: Some(true),
        })
    }
    fn send_app_msg_with_source(
        &self,
        state: &mut AccountState,
        params: &wechat_protocol::forward::AppMsgSendParams,
        _msg_source: Option<&str>,
    ) -> Result<(wechat_protocol::media_send::MediaSendResult, Option<u32>)> {
        // The simulator stores the message at the client's time, so that is its server time.
        let result = self.send_app_msg(state, params)?;
        let accepted = result.status == wechat_protocol::media_send::SendStatus::ServerAccepted;
        Ok((result, accepted.then_some(params.created_at)))
    }
    fn create_message_reminder(
        &self,
        state: &mut AccountState,
        input: &wechat_protocol::message_reminders::MessageReminderInput,
    ) -> Result<String> {
        self.validate_state(state)?;
        crate::message_reminders_fixture::create_message_reminder(
            self.address,
            &state.own_username,
            input,
        )
    }
    fn remove_message_reminder(&self, state: &mut AccountState, id: &str) -> Result<()> {
        self.validate_state(state)?;
        crate::message_reminders_fixture::remove_message_reminder(
            self.address,
            &state.own_username,
            id,
        )
    }
    fn message_reminders(
        &self,
        state: &mut AccountState,
    ) -> Result<Vec<wechat_protocol::message_reminders::PendingMessageReminder>> {
        self.validate_state(state)?;
        crate::message_reminders_fixture::message_reminders(self.address, &state.own_username)
    }
    fn push_connection(&self, state: &AccountState) -> Result<Box<dyn PushConnection>> {
        Ok(Box::new(SimulatorPush {
            upstream: self.clone(),
            session: self.session(state)?,
            sequence: 0,
        }))
    }
}

struct SimulatorChallenge {
    upstream: SimulatorUpstream,
    challenge: Challenge,
}
impl LoginChallenge for SimulatorChallenge {
    fn qr_png(&self) -> &[u8] {
        &self.challenge.qr_png
    }
    fn expires_at(&self) -> u32 {
        self.challenge.expires_at
    }
    fn poll(
        &mut self,
        deadline: Instant,
        cancelled: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Result<LoginStatus> {
        ensure!(
            !cancelled() && Instant::now() < deadline,
            "simulator_login_cancelled"
        );
        let initial = self.challenge.status;
        let wait_until = deadline.min(Instant::now() + LOGIN_POLL_WINDOW);
        loop {
            ensure!(!cancelled(), "simulator_login_cancelled");
            let polled: Challenge = self.upstream.rpc(&Request::PollLogin {
                challenge: self.challenge.id.clone(),
            })?;
            // Keep the immutable QR PNG returned by StartLogin/RefreshLogin.
            self.challenge.status = polled.status;
            self.challenge.expires_at = polled.expires_at;
            let waiting = self.challenge.status == LoginStatus::Pending
                || (self.challenge.status == LoginStatus::Scanned
                    && initial == LoginStatus::Scanned);
            if !waiting {
                return Ok(self.challenge.status);
            }
            let remaining = wait_until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(self.challenge.status);
            }
            ensure!(!cancelled(), "simulator_login_cancelled");
            std::thread::sleep(remaining.min(LOGIN_POLL_STEP));
            ensure!(!cancelled(), "simulator_login_cancelled");
            if Instant::now() >= deadline {
                return Ok(self.challenge.status);
            }
        }
    }
    fn complete(&mut self) -> Result<AccountState> {
        let reply: Authorization = self.upstream.rpc(&Request::CompleteLogin {
            challenge: self.challenge.id.clone(),
        })?;
        self.upstream.validate_state(&reply.state)?;
        Ok(reply.state)
    }
    fn refresh(&self) -> Result<Box<dyn LoginChallenge>> {
        self.upstream.challenge(Request::RefreshLogin {
            challenge: self.challenge.id.clone(),
        })
    }
}
struct SimulatorPush {
    upstream: SimulatorUpstream,
    session: Session,
    sequence: u64,
}
impl PushConnection for SimulatorPush {
    fn heartbeat(&mut self, state: &mut AccountState, cursor: &[u8]) -> Result<Heartbeat> {
        self.upstream.heartbeat(state, cursor)
    }
    fn sync(&mut self, state: &mut AccountState, cursor: &[u8], _scene: u32) -> Result<SyncBatch> {
        self.upstream.sync(state, cursor)
    }
    fn poll(&mut self, timeout: Duration) -> Result<Option<Notification>> {
        let session = Session {
            account: self.session.account.clone(),
            generation: self.session.generation,
        };
        let reply: PollReply = self.upstream.rpc(&Request::Poll {
            session,
            after: self.sequence,
        })?;
        self.sequence = reply.sequence;
        let selector = u32::from(reply.notified)
            | if reply.moments {
                moments::SYNC_SELECTOR
            } else {
                0
            }
            | if reply.openim {
                wechat_protocol::openim::OPENIM_SELECTOR
            } else {
                0
            };
        if selector != 0 {
            return Ok(Some(Notification {
                command: SYNC_NOTIFY_COMMAND,
                selector,
            }));
        }
        if reply.favorites {
            return Ok(Some(Notification {
                command: FAVORITES_NOTIFY_COMMAND,
                selector: 0,
            }));
        }
        std::thread::sleep(timeout.min(Duration::from_millis(100)));
        Ok(None)
    }
}

#[cfg(test)]
#[path = "adapter_tests.rs"]
mod tests;
