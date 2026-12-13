//! Inspecting and opening ordinary WeChat Pay red packets (`49/2001`,
//! `sceneid=1002`), following the official Linux 4.1.13.26 client:
//! `receivewxhb` (CGI 1581) checks the cover and returns `timingIdentifier`;
//! `openwxhb` (CGI 1685) claims once and is never retried automatically;
//! `qrydetailwxhb` (CGI 1585) loads receipt details and paginated records.
//! Settled status is saved only in `redEnvelopeTable` in `general.db`.
use super::super::*;
use crate::{
    RedPacketClaimRecord, RedPacketDetail, RedPacketKind, RedPacketOpenOutcome,
    RedPacketOpenResult, RedPacketQuery, RedPacketRefusal, RedPacketStatus, RedPacketView,
};
use anyhow::ensure;
use wechat_error::{codes, ErrorCode};
use wechat_protocol::red_packets::{
    RedPacketBase, RedPacketDetailData, RedPacketDetailPage, RedPacketDetailReply,
    RedPacketDetailRequest, RedPacketOpenReply, RedPacketOpenRequest, RedPacketReceiveReply,
    RedPacketRef, DEFAULT_DETAIL_LIMIT, MAX_DETAIL_LIMIT,
};

struct Target {
    message_id: String,
    server_id: u64,
    thread: String,
    sender: String,
    own: String,
    scene: i64,
    red_packet: RedPacketRef,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Receive,
    Open(Box<RedPacketOpenRequest>),
    Detail(RedPacketDetailRequest),
}

enum Remote {
    Receive(RedPacketReceiveReply),
    Open(Box<RedPacketOpenReply>),
    Detail(RedPacketDetailReply),
}

struct OpenRefusal {
    refusal: RedPacketRefusal,
    service_code: Option<i32>,
    retcode: Option<i32>,
    error_message: Option<String>,
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn clean_system_message(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    crate::payments::notice_text(trimmed)
        .or_else(|| (!trimmed.contains('<')).then(|| trimmed.to_owned()))
}

fn live_status(hb_status: i32, receive_status: i32, group: bool, own: bool) -> RedPacketStatus {
    let received = receive_status == 2;
    match hb_status {
        6 => RedPacketStatus::Expired,
        5 if !received => RedPacketStatus::Expired,
        3 | 5 if received => RedPacketStatus::Opened,
        4 if received || (!group && !own) => RedPacketStatus::Opened,
        4 => RedPacketStatus::AllOpened,
        2 | 3 => RedPacketStatus::Unopened,
        _ => RedPacketStatus::Unknown,
    }
}

fn can_view_details(base: &RedPacketBase) -> bool {
    base.receive_status == 2
        || base.is_sender
        || base.hb_type == 1
        || (base.hb_type == 3 && base.hb_status == 4)
}

fn valid_timestamp_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn has_detail_data(detail: &RedPacketDetailData) -> bool {
    detail.amount > 0
        || detail.received_count > 0
        || detail.total_count > 0
        || !detail.records.is_empty()
        || !detail.head_title.trim().is_empty()
}

fn build_detail(data: &RedPacketDetailData, offset: u32) -> RedPacketDetail {
    let records: Vec<RedPacketClaimRecord> = data
        .records
        .iter()
        .map(|item| RedPacketClaimRecord {
            recipient_name: item.receive_name.clone(),
            recipient_username: non_empty(&item.username),
            amount_cents: item.amount,
            received_at_text: non_empty(&item.receive_time),
            game_tips: non_empty(&item.game_tips),
            answer: non_empty(&item.answer),
        })
        .collect();
    let loaded = offset.saturating_add(u32::try_from(records.len()).unwrap_or(0));
    let total = u32::try_from(data.received_count).unwrap_or(0);
    let last_timestamp = data
        .records
        .last()
        .map(|item| item.receive_time.trim())
        .filter(|ts| valid_timestamp_token(ts))
        .map(str::to_owned);
    let (next_offset, before_timestamp) = if !records.is_empty() && loaded < total {
        match last_timestamp {
            Some(ts) => (Some(loaded), Some(ts)),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    RedPacketDetail {
        amount_cents: data.amount,
        received_count: data.received_count,
        received_amount_cents: data.received_amount,
        total_count: data.total_count,
        total_amount_cents: data.total_amount,
        head_title: non_empty(&data.head_title),
        change_wording: non_empty(&data.change_wording),
        records,
        next_offset,
        before_timestamp,
    }
}

/// Official Linux 4.1.13.26 `openwxhb` refusal precedence (`0x55c23a0`).
fn classify_open_refusal(reply: &RedPacketOpenReply) -> Option<OpenRefusal> {
    if !reply.base.result.succeeded() {
        return Some(OpenRefusal {
            refusal: RedPacketRefusal::Other,
            service_code: (reply.base.result.service_code != 0)
                .then_some(reply.base.result.service_code),
            retcode: (reply.base.result.retcode != 0).then_some(reply.base.result.retcode),
            error_message: non_empty(&reply.base.result.retmsg),
        });
    }
    if let Some(info) = &reply.real_name_info {
        if matches!(info.guide_flag, 1 | 2) {
            return Some(OpenRefusal {
                refusal: RedPacketRefusal::RealNameRequired,
                service_code: None,
                retcode: None,
                error_message: non_empty(&info.guide_wording),
            });
        }
    }
    if let Some(intercept) = &reply.intercept {
        if intercept.win_type != 0 {
            return Some(OpenRefusal {
                refusal: RedPacketRefusal::Intercepted,
                service_code: None,
                retcode: None,
                error_message: non_empty(&intercept.wording),
            });
        }
    }
    if let Some(jump) = &reply.jump_remind {
        if let Some(wording) = non_empty(&jump.wording) {
            return Some(OpenRefusal {
                refusal: RedPacketRefusal::PhoneRequired,
                service_code: None,
                retcode: None,
                error_message: Some(wording),
            });
        }
    }
    None
}

fn map_status_error(error: anyhow::Error) -> anyhow::Error {
    if ErrorCode::of(&error).is_some() || wechat_protocol::is_session_rejected(&error) {
        error
    } else {
        error.context(codes::RED_PACKET_STATUS_UNAVAILABLE)
    }
}

fn validate_query(query: &RedPacketQuery) -> Result<(u32, Option<RedPacketDetailPage>, bool)> {
    let limit = query.limit.unwrap_or(DEFAULT_DETAIL_LIMIT);
    ensure!(
        (1..=MAX_DETAIL_LIMIT).contains(&limit),
        codes::INVALID_REQUEST
    );
    let ts = query
        .before_timestamp
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if query.detail == Some(false) && (query.offset.is_some() || ts.is_some()) {
        bail!(codes::INVALID_REQUEST);
    }
    let page = match (query.offset, ts) {
        (None, None) => None,
        (Some(0), None) => None,
        (Some(offset), Some(ts)) => {
            ensure!(valid_timestamp_token(ts), codes::INVALID_REQUEST);
            Some(RedPacketDetailPage {
                offset,
                before_timestamp: ts.to_owned(),
            })
        }
        (Some(_), None) | (None, Some(_)) => bail!(codes::INVALID_REQUEST),
    };
    let want_detail = query.detail == Some(true) || query.offset.is_some() || page.is_some();
    Ok((limit, page, want_detail))
}

fn build_view(
    target: &Target,
    base: &RedPacketBase,
    sender_name: Option<String>,
    extra_message: Option<String>,
    can_open: bool,
    detail: Option<RedPacketDetail>,
) -> RedPacketView {
    let group = target.red_packet.is_group();
    let own = base.is_sender || target.sender == target.own;
    RedPacketView {
        message_id: target.message_id.clone(),
        kind: RedPacketKind::from_wire(base.hb_type),
        red_packet_status: live_status(base.hb_status, base.receive_status, group, own),
        can_open,
        can_view_details: can_view_details(base),
        is_sender: base.is_sender,
        sender_name,
        sender_username: non_empty(&base.sender_username),
        wishing: non_empty(&base.wishing),
        status_message: non_empty(&base.status_message),
        extra_message,
        detail,
    }
}

fn empty_open_result(message_id: &str) -> RedPacketOpenResult {
    RedPacketOpenResult {
        message_id: message_id.to_owned(),
        outcome: RedPacketOpenOutcome::Unknown,
        sent: false,
        kind: None,
        red_packet_status: None,
        sender_name: None,
        sender_username: None,
        wishing: None,
        status_message: None,
        system_message: None,
        detail: None,
        refusal: None,
        service_code: None,
        retcode: None,
        error_message: None,
    }
}

fn apply_base_to_result(
    result: &mut RedPacketOpenResult,
    target: &Target,
    base: &RedPacketBase,
    sender_name: Option<String>,
) {
    let group = target.red_packet.is_group();
    let own = base.is_sender || target.sender == target.own;
    result.kind = Some(RedPacketKind::from_wire(base.hb_type));
    result.red_packet_status = Some(live_status(base.hb_status, base.receive_status, group, own));
    if sender_name.is_some() {
        result.sender_name = sender_name;
    }
    if let Some(username) = non_empty(&base.sender_username) {
        result.sender_username = Some(username);
    }
    if let Some(wishing) = non_empty(&base.wishing) {
        result.wishing = Some(wishing);
    }
    result.status_message = non_empty(&base.status_message);
}

impl Core {
    /// Inspect an ordinary red packet's cover state, receipt details or
    /// paginated claim records. Moves no money.
    pub async fn inspect_red_packet(
        self: &Arc<Self>,
        account: &str,
        message: &str,
        query: RedPacketQuery,
    ) -> Result<RedPacketView> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        crate::source_message_id(message)?;
        let (limit, page, want_detail) = validate_query(&query)?;
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        let turn = self.lock_operation(account, "red_packet_action").await?;
        let message = message.to_owned();
        // Move `turn` into the blocking task so dropping the caller future
        // mid-RPC does not release the per-account turn early.
        self.session_request(account, "red_packet_action", |fence| async move {
            let guard = self.lock_account(account).await?;
            let (core, account) = (self.clone(), account.to_owned());
            blocking(move || {
                let _turn = turn;
                let target = core.resolve_red_packet(&account, &message)?;
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                core.run_red_packet(
                    &account,
                    &target,
                    &fence,
                    |state, call| {
                        core.dispatch_red_packet(&mut permit, &account, state, &target, call)
                    },
                    |core, remote| {
                        core.inspect_red_packet_steps(
                            &account,
                            &target,
                            &fence,
                            limit,
                            page,
                            want_detail,
                            remote,
                        )
                    },
                )
            })
            .await
        })
        .await
    }

    /// Open an eligible ordinary red packet. Sends `receivewxhb` first, then
    /// `openwxhb` at most once when openable. Never retries `openwxhb`.
    pub async fn open_red_packet(
        self: &Arc<Self>,
        account: &str,
        message: &str,
    ) -> Result<RedPacketOpenResult> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        crate::source_message_id(message)?;
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        let turn = self.lock_operation(account, "red_packet_action").await?;
        let message = message.to_owned();
        // Move `turn` into the blocking task so dropping the caller future
        // mid-`openwxhb` cannot release the turn while the request is in flight.
        self.session_request(account, "red_packet_action", |fence| async move {
            let guard = self.lock_account(account).await?;
            let (core, account) = (self.clone(), account.to_owned());
            blocking(move || {
                let _turn = turn;
                let target = core.resolve_red_packet(&account, &message)?;
                let nickname = core.own_nickname(&account, &target.own);
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                core.run_red_packet(
                    &account,
                    &target,
                    &fence,
                    |state, call| {
                        core.dispatch_red_packet(&mut permit, &account, state, &target, call)
                    },
                    |core, remote| {
                        core.open_red_packet_steps(
                            &account,
                            &target,
                            &fence,
                            nickname.as_deref(),
                            remote,
                        )
                    },
                )
            })
            .await
        })
        .await
    }

    fn dispatch_red_packet(
        &self,
        permit: &mut crate::account_network::AccountNetworkPermit,
        account: &str,
        state: &mut AccountState,
        target: &Target,
        call: Call,
    ) -> Result<Remote> {
        permit.transfer(self, account, || {
            let upstream = self.account_upstream(account)?;
            match call {
                Call::Receive => upstream
                    .receive_red_packet(state, &target.red_packet)
                    .map(Remote::Receive),
                Call::Open(request) => upstream
                    .open_red_packet(state, &request)
                    .map(|reply| Remote::Open(Box::new(reply))),
                Call::Detail(request) => upstream
                    .query_red_packet_detail(state, &request)
                    .map(Remote::Detail),
            }
        })
    }

    fn resolve_red_packet(&self, account: &str, message: &str) -> Result<Target> {
        let own = self.account_state(account)?.own_username.clone();
        let target = self
            .profile_reader(account)?
            .message(&crate::source_message_id(message)?, Some(&own))?;
        let thread = target
            .peer
            .clone()
            .filter(|peer| !peer.is_empty())
            .context(codes::RED_PACKET_TARGET_UNAVAILABLE)?;
        let server_id = target
            .server_message_id
            .as_deref()
            .and_then(|id| id.parse::<u64>().ok())
            .filter(|id| *id != 0)
            .context(codes::RED_PACKET_TARGET_UNAVAILABLE)?;
        let fields = crate::payments::stored_red_packet(&target)
            .filter(|fields| fields.scene == 1002)
            .context(codes::RED_PACKET_TARGET_UNAVAILABLE)?;
        let red_packet = RedPacketRef {
            send_id: fields.send_id,
            channel_id: fields.channel_id,
            native_url: fields.native_url,
            chat: thread.clone(),
        };
        red_packet
            .validate()
            .context(codes::RED_PACKET_TARGET_UNAVAILABLE)?;
        let sender = target
            .sender
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                if target.outgoing == Some(true) {
                    own.clone()
                } else {
                    thread.clone()
                }
            });
        Ok(Target {
            message_id: message.to_owned(),
            server_id,
            thread,
            sender,
            own,
            scene: fields.scene,
            red_packet,
        })
    }

    fn own_nickname(&self, account: &str, own: &str) -> Option<String> {
        self.profile_reader(account)
            .ok()?
            .contact(own)
            .ok()?
            .nickname
            .and_then(|name| non_empty(&name))
            .filter(|name| name.len() <= 512 && !name.chars().any(char::is_control))
    }

    fn run_red_packet<T, F, G>(
        &self,
        account: &str,
        target: &Target,
        fence: &SessionFence,
        mut remote: F,
        steps: G,
    ) -> Result<T>
    where
        F: FnMut(&mut AccountState, Call) -> Result<Remote>,
        G: FnOnce(&Self, &mut dyn FnMut(Call) -> Result<Remote>) -> Result<T>,
    {
        let mut state = self.session_state(account, fence)?;
        if state.own_username != target.own {
            bail!(codes::ACCOUNT_IDENTITY_MISMATCH);
        }
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let desired = self.store.runtime(account, "desired")?;
        let result = steps(self, &mut |call| remote(&mut state, call));
        let _ = self.save_network_state(account, &state, &expected, fence, desired.as_deref());
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn inspect_red_packet_steps(
        &self,
        account: &str,
        target: &Target,
        fence: &SessionFence,
        limit: u32,
        page: Option<RedPacketDetailPage>,
        want_detail: bool,
        remote: &mut dyn FnMut(Call) -> Result<Remote>,
    ) -> Result<RedPacketView> {
        if want_detail {
            let offset = page.as_ref().map_or(0, |p| p.offset);
            let req = RedPacketDetailRequest {
                red_packet: target.red_packet.clone(),
                limit,
                page,
            };
            let reply = match remote(Call::Detail(req)).map_err(map_status_error)? {
                Remote::Detail(reply) => reply,
                _ => bail!(codes::RED_PACKET_STATUS_UNAVAILABLE),
            };
            self.session_state(account, fence)?;
            if !reply.base.result.succeeded() {
                bail!(codes::RED_PACKET_STATUS_UNAVAILABLE);
            }
            self.save_red_packet_status(account, target, fence, &reply.base);
            let detail = build_detail(&reply.detail, offset);
            return Ok(build_view(
                target,
                &reply.base,
                non_empty(&reply.detail.sender_nickname),
                None,
                false,
                Some(detail),
            ));
        }

        let receive = match remote(Call::Receive).map_err(map_status_error)? {
            Remote::Receive(reply) => reply,
            _ => bail!(codes::RED_PACKET_STATUS_UNAVAILABLE),
        };
        self.session_state(account, fence)?;
        if !receive.base.result.succeeded() {
            bail!(codes::RED_PACKET_STATUS_UNAVAILABLE);
        }
        self.save_red_packet_status(account, target, fence, &receive.base);
        let mut detail = None;
        let mut base = receive.base.clone();
        let mut sender_name = non_empty(&receive.sender_nickname);
        if receive.skips_cover() {
            let req = RedPacketDetailRequest {
                red_packet: target.red_packet.clone(),
                limit,
                page: None,
            };
            if let Ok(Remote::Detail(reply)) = remote(Call::Detail(req)) {
                if reply.base.result.succeeded() {
                    self.save_red_packet_status(account, target, fence, &reply.base);
                    sender_name = non_empty(&reply.detail.sender_nickname).or(sender_name);
                    if base.wishing.is_empty() && !reply.base.wishing.is_empty() {
                        base.wishing = reply.base.wishing.clone();
                    }
                    detail = Some(build_detail(&reply.detail, 0));
                }
            }
        }
        Ok(build_view(
            target,
            &base,
            sender_name,
            non_empty(&receive.extra_message),
            receive.can_open(),
            detail,
        ))
    }

    fn open_red_packet_steps(
        &self,
        account: &str,
        target: &Target,
        fence: &SessionFence,
        nickname: Option<&str>,
        remote: &mut dyn FnMut(Call) -> Result<Remote>,
    ) -> Result<RedPacketOpenResult> {
        let mut result = empty_open_result(&target.message_id);
        let receive = match remote(Call::Receive).map_err(map_status_error)? {
            Remote::Receive(reply) => reply,
            _ => bail!(codes::RED_PACKET_STATUS_UNAVAILABLE),
        };
        self.session_state(account, fence)?;
        if !receive.base.result.succeeded() {
            if receive.base.result.service_code != 0 {
                bail!(codes::RED_PACKET_STATUS_UNAVAILABLE);
            }
            result.outcome = RedPacketOpenOutcome::Refused;
            result.refusal = Some(RedPacketRefusal::Other);
            result.retcode = Some(receive.base.result.retcode);
            result.error_message = non_empty(&receive.base.result.retmsg);
            return Ok(result);
        }
        self.save_red_packet_status(account, target, fence, &receive.base);
        apply_base_to_result(
            &mut result,
            target,
            &receive.base,
            non_empty(&receive.sender_nickname),
        );
        if !receive.can_open() {
            result.outcome = RedPacketOpenOutcome::Settled;
            if receive.skips_cover() {
                result.detail = self.fetch_detail_best_effort(account, target, fence, remote);
            }
            return Ok(result);
        }

        let open_request = RedPacketOpenRequest {
            red_packet: target.red_packet.clone(),
            timing_identifier: receive.timing_identifier,
            nickname: nickname.map(str::to_owned),
        };
        open_request
            .validate()
            .map_err(|error| error.context(codes::RED_PACKET_STATUS_UNAVAILABLE))?;
        self.session_state(account, fence)?;

        result.sent = true;
        match remote(Call::Open(Box::new(open_request))) {
            Ok(Remote::Open(open)) => {
                if let Some(refused) = classify_open_refusal(&open) {
                    result.outcome = RedPacketOpenOutcome::Refused;
                    result.refusal = Some(refused.refusal);
                    result.service_code = refused.service_code;
                    result.retcode = refused.retcode;
                    result.error_message = refused.error_message;
                    return Ok(result);
                }
                self.save_red_packet_status(account, target, fence, &open.base);
                apply_base_to_result(
                    &mut result,
                    target,
                    &open.base,
                    non_empty(&open.detail.sender_nickname),
                );
                result.detail = if open.base.receive_status == 2 || has_detail_data(&open.detail) {
                    Some(build_detail(&open.detail, 0))
                } else {
                    None
                };
                result.system_message = clean_system_message(&open.system_message);
                result.outcome = if open.base.receive_status == 2 {
                    RedPacketOpenOutcome::Done
                } else {
                    RedPacketOpenOutcome::Settled
                };
                Ok(result)
            }
            Err(error)
                if error.is::<wechat_protocol::NativeRequestNotSubmitted>()
                    || wechat_protocol::is_session_rejected(&error) =>
            {
                Err(map_status_error(error))
            }
            _ => {
                // Reply lost after sending `openwxhb`: never resend. Reconcile
                // once with read-only `receivewxhb`.
                self.reconcile_lost_open(account, target, fence, &mut result, remote);
                Ok(result)
            }
        }
    }

    fn fetch_detail_best_effort(
        &self,
        account: &str,
        target: &Target,
        fence: &SessionFence,
        remote: &mut dyn FnMut(Call) -> Result<Remote>,
    ) -> Option<RedPacketDetail> {
        let req = RedPacketDetailRequest {
            red_packet: target.red_packet.clone(),
            limit: DEFAULT_DETAIL_LIMIT,
            page: None,
        };
        if let Ok(Remote::Detail(reply)) = remote(Call::Detail(req)) {
            if reply.base.result.succeeded() {
                self.save_red_packet_status(account, target, fence, &reply.base);
                return Some(build_detail(&reply.detail, 0));
            }
        }
        None
    }

    fn reconcile_lost_open(
        &self,
        account: &str,
        target: &Target,
        fence: &SessionFence,
        result: &mut RedPacketOpenResult,
        remote: &mut dyn FnMut(Call) -> Result<Remote>,
    ) {
        let Ok(Remote::Receive(after)) = remote(Call::Receive) else {
            result.outcome = RedPacketOpenOutcome::Unknown;
            return;
        };
        if !after.base.result.succeeded() {
            result.outcome = RedPacketOpenOutcome::Unknown;
            return;
        }
        self.save_red_packet_status(account, target, fence, &after.base);
        apply_base_to_result(
            result,
            target,
            &after.base,
            non_empty(&after.sender_nickname),
        );
        if after.base.receive_status == 2 {
            result.detail = self.fetch_detail_best_effort(account, target, fence, remote);
            result.outcome = RedPacketOpenOutcome::Done;
        } else if !after.can_open() && matches!(after.base.hb_status, 4..=6) {
            result.outcome = RedPacketOpenOutcome::Settled;
        } else {
            result.outcome = RedPacketOpenOutcome::Unknown;
        }
    }

    /// Save the red packet status in `redEnvelopeTable` and emit
    /// `message.updated` once per status transition.
    fn save_red_packet_status(
        &self,
        account: &str,
        target: &Target,
        fence: &SessionFence,
        base: &RedPacketBase,
    ) {
        if base.hb_status <= 0 || self.session_state(account, fence).is_err() {
            return;
        }
        let _ = self.write_red_packet_status(account, target, base);
    }

    fn write_red_packet_status(
        &self,
        account: &str,
        target: &Target,
        base: &RedPacketBase,
    ) -> Result<()> {
        let intent = format!("red-packet-status:{}", target.message_id);
        self.ensure_request_database(account, &intent)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let sender = non_empty(&base.sender_username).unwrap_or_else(|| target.sender.clone());
        let record = wechat_profile::RedPacketRecord {
            message_server_id: target.server_id,
            session: target.thread.clone(),
            sender,
            native_url: target.red_packet.native_url.clone(),
            send_id: target.red_packet.send_id.clone(),
            scene: target.scene,
            status: i64::from(base.hb_status),
            kind: i64::from(base.hb_type),
            receive_status: i64::from(base.receive_status),
        };
        let options = self.write_options(account, &intent)?;
        let saved = wechat_profile::apply_red_packet_action_update(
            &location,
            &keys,
            &record,
            &target.own,
            &options,
        )?;
        let event_receipt = format!(
            "red-packet-status:{}:{}:{}:{}",
            target.message_id, saved.status, saved.kind, saved.receive_status
        );
        self.announce_payment(
            account,
            &saved.session,
            saved.message_server_id,
            saved.sender == target.own,
            &event_receipt,
            "red_packet_action",
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "red_packet_actions_tests.rs"]
mod tests;
