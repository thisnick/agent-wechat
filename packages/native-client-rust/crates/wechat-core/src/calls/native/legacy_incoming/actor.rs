//! Signaling and media lifecycle state machine for one incoming legacy VoIP voice call.

use super::legacy_trace_enabled;
use crate::calls::native::incoming::{reply_prepared, Command, Mailbox, PreparationReply};
use crate::calls::native::*;
use crate::calls::notifications::{
    IncomingCancellation, IncomingPreparation, IncomingRequest, IncomingRing,
};
use std::sync::mpsc::RecvTimeoutError;
use wechat_protocol::calls::legacy::{
    decode_voip_ack_response, decode_voip_answer_response, decode_voip_heartbeat_response,
    decode_voip_shutdown_response, decode_voip_sync_response, encode_voip_ack_request,
    encode_voip_answer_request, encode_voip_heartbeat_request, encode_voip_shutdown_request,
    encode_voip_sync_request, is_legacy_room_closed, merge_voip_sync_key, LegacyAckStatus,
    LegacyAnswerChoice, LegacyCallRoute, LegacyRelayData, LegacySyncCommand, LegacyVoiceInvite,
    DEFAULT_LINUX_CAP_INFO,
};

#[cfg(not(test))]
const RING_SYNC_INTERVAL: Duration = Duration::from_secs(1);
#[cfg(test)]
const RING_SYNC_INTERVAL: Duration = Duration::from_millis(25);

#[cfg(not(test))]
const CONNECTED_SYNC_INTERVAL: Duration = Duration::from_secs(2);
#[cfg(test)]
const CONNECTED_SYNC_INTERVAL: Duration = Duration::from_millis(25);

#[cfg(not(test))]
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
#[cfg(test)]
const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(40);

#[cfg(not(test))]
const COMMAND_POLL_SLICE: Duration = Duration::from_millis(50);
#[cfg(test)]
const COMMAND_POLL_SLICE: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Invited,
    Acknowledged,
    Joined,
    Finished,
}

pub(super) struct LegacyActor {
    inner: Arc<Inner>,
    worker: Arc<Worker>,
    core: Arc<Core>,
    request: IncomingRequest,
    invite: LegacyVoiceInvite,
    mailbox: Arc<Mailbox>,
    commands: Receiver<Command>,
    audio: Option<Receiver<QueuedAudio>>,
    prepared: PreparationReply,
    transport: FencedTransport,
    state: AccountState,
    peer_id: [u8; 12],
    room_member_id: u32,
    sync_key: Vec<u8>,
    relay_data: Option<LegacyRelayData>,
    phase: Phase,
    sink: Option<BackendSink>,
    media: Option<thread::JoinHandle<Result<()>>>,
    joined_at: Option<Instant>,
    joined_deadline: Option<Instant>,
    trace: bool,
}

impl LegacyActor {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        inner: Arc<Inner>,
        worker: Arc<Worker>,
        request: IncomingRequest,
        invite: LegacyVoiceInvite,
        mailbox: Arc<Mailbox>,
        commands: Receiver<Command>,
        audio: Receiver<QueuedAudio>,
        prepared: PreparationReply,
        runtime: tokio::runtime::Handle,
    ) -> Result<Self> {
        let core = inner.core.upgrade().context("Call core closed")?;
        let admitted = core.call_authority(&worker.lease.authority().account_id)?;
        ensure!(
            admitted.current()
                && admitted.authority() == worker.lease.authority()
                && request.guard.is_current(),
            "Incoming account admission revoked"
        );
        begin_operational_call(&worker, &core, &runtime)?;
        let state = core.account_state(&worker.lease.authority().account_id)?;
        ensure!(
            state.own_username == request.notification.own_username,
            "Incoming account identity changed"
        );
        let transport = FencedTransport {
            core: inner.core.clone(),
            account: worker.lease.authority().account_id.clone(),
            lease: worker.lease.clone(),
            call_id: worker.identity.call_id().into(),
            ordinal: AtomicU64::new(1),
            worker: worker.clone(),
            admission: ControlAdmission::Incoming(request.guard.clone()),
            runtime,
            timeout: CALL_RPC_TIMEOUT,
            #[cfg(test)]
            test_io: inner.test_io.clone(),
        };
        Ok(Self {
            inner,
            worker,
            core,
            request,
            invite,
            mailbox,
            commands,
            audio: Some(audio),
            prepared,
            transport,
            state,
            peer_id: crypto::random::<12>()?,
            room_member_id: 1,
            sync_key: Vec::new(),
            relay_data: None,
            phase: Phase::Invited,
            sink: None,
            media: None,
            joined_at: None,
            joined_deadline: None,
            trace: legacy_trace_enabled(),
        })
    }

    pub(super) fn run(mut self) -> Result<()> {
        if self.drain_commands(Duration::ZERO)? {
            return Ok(());
        }
        self.send_voip_ack()?;
        if self.phase == Phase::Finished {
            return Ok(());
        }
        self.register_member()?;
        ensure!(
            reply_prepared(&self.prepared, IncomingPreparation::Acked),
            "Legacy incoming preparation receiver closed"
        );
        let mut last_sync = Instant::now();
        let mut last_heartbeat = Instant::now();
        loop {
            if self.drain_commands(COMMAND_POLL_SLICE)? {
                return Ok(());
            }
            ensure!(
                self.worker.authorized(),
                "Incoming account authority revoked"
            );
            match self.phase {
                Phase::Acknowledged => {
                    if self.step_ringing(&mut last_sync)? {
                        return Ok(());
                    }
                }
                Phase::Joined => {
                    if self.step_joined(&mut last_sync, &mut last_heartbeat)? {
                        return Ok(());
                    }
                }
                Phase::Finished => return Ok(()),
                Phase::Invited => bail!("Unexpected legacy phase"),
            }
        }
    }

    fn verify_room_echo(&self, room_id: u32, room_key: u64) -> Result<()> {
        ensure!(
            room_id == 0 || room_id == self.invite.room_id,
            "Legacy response room_id mismatch"
        );
        ensure!(
            room_key == 0 || room_key == self.invite.room_key,
            "Legacy response room_key mismatch"
        );
        Ok(())
    }

    fn send_voip_ack(&mut self) -> Result<()> {
        let req = encode_voip_ack_request(
            &self.state,
            self.invite.room_id,
            self.invite.room_key,
            &self.request.notification.caller_username,
            LegacyAckStatus::Ringing,
            &self.peer_id,
            &DEFAULT_LINUX_CAP_INFO,
            unix_ms()?,
        )?;
        let raw =
            self.transport
                .call_legacy_rpc(&mut self.state, LegacyCallRoute::VoipAck, &req)?;
        let resp = decode_voip_ack_response(&raw)?;
        if self.trace {
            eprintln!(
                "[wechat-call-legacy] voipack ret={} room={} member={} pre_connect={} has_relay={}",
                resp.ret,
                resp.room_id,
                resp.room_member_id,
                resp.pre_connect,
                resp.relay_data.is_some()
            );
        }
        if is_legacy_room_closed(resp.ret) {
            self.phase = Phase::Finished;
            return Ok(());
        }
        ensure!(resp.ret == 0, "Legacy VoipAck rejected ({})", resp.ret);
        self.verify_room_echo(resp.room_id, resp.room_key)?;
        if resp.room_member_id != 0 {
            self.room_member_id = resp.room_member_id;
        }
        if let Some(relay) = resp.relay_data {
            self.adopt_relay_data(relay);
        }
        self.phase = Phase::Acknowledged;
        Ok(())
    }

    fn step_ringing(&mut self, last_sync: &mut Instant) -> Result<bool> {
        let ring = self
            .core
            .call_service(&self.worker.lease.authority().account_id)
            .map_or(IncomingRing::Revoked, |service| {
                service.incoming_ring(self.worker.lease.authority(), &self.worker.identity)
            });
        match ring {
            IncomingRing::Ringing if !self.worker.stop.load(Ordering::Acquire) => {
                if last_sync.elapsed() >= RING_SYNC_INTERVAL {
                    *last_sync = Instant::now();
                    if self.poll_voip_sync()? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            IncomingRing::Claimed if !self.worker.stop.load(Ordering::Acquire) => Ok(false),
            IncomingRing::Expired => {
                if self.drain_commands(Duration::ZERO)? {
                    return Ok(true);
                }
                if self.phase != Phase::Acknowledged {
                    return Ok(false);
                }
                self.send_shutdown()?;
                self.phase = Phase::Finished;
                Ok(true)
            }
            IncomingRing::Ringing
            | IncomingRing::Unready
            | IncomingRing::Claimed
            | IncomingRing::Revoked => {
                bail!("Unowned legacy incoming admission expired");
            }
        }
    }

    fn local_stop_requested(&self) -> bool {
        self.worker.stop.load(Ordering::Acquire)
            || self.worker.media_stop.load(Ordering::Acquire)
            || self
                .sink
                .as_ref()
                .is_some_and(BackendSink::has_accepted_end)
            || self
                .joined_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
    }

    fn finish_local_shutdown(&mut self) -> Result<bool> {
        self.stop_media();
        self.send_shutdown()?;
        self.phase = Phase::Finished;
        Ok(true)
    }

    fn step_joined(
        &mut self,
        last_sync: &mut Instant,
        last_heartbeat: &mut Instant,
    ) -> Result<bool> {
        self.drain_direct_commands();
        if self.local_stop_requested() {
            return self.finish_local_shutdown();
        }
        self.maybe_start_media()?;
        if last_sync.elapsed() >= CONNECTED_SYNC_INTERVAL {
            *last_sync = Instant::now();
            if self.poll_voip_sync()? {
                self.stop_media();
                self.phase = Phase::Finished;
                return Ok(true);
            }
            if self.local_stop_requested() {
                return self.finish_local_shutdown();
            }
            self.maybe_start_media()?;
        }
        if last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
            *last_heartbeat = Instant::now();
            let req = encode_voip_heartbeat_request(
                &self.state,
                self.invite.room_id,
                self.invite.room_key,
                unix_ms()?,
            )?;
            let raw = match self.transport.call_legacy_rpc(
                &mut self.state,
                LegacyCallRoute::VoipHeartBeat,
                &req,
            ) {
                Ok(raw) => raw,
                Err(error) if error.is::<CallRpcNotSubmitted>() => {
                    if self.local_stop_requested() {
                        return self.finish_local_shutdown();
                    }
                    return Ok(false);
                }
                Err(error) => return Err(error),
            };
            let resp = decode_voip_heartbeat_response(&raw)?;
            if self.trace {
                eprintln!(
                    "[wechat-call-legacy] voipheartbeat ret={} ts={}",
                    resp.ret, resp.timestamp
                );
            }
            if is_legacy_room_closed(resp.ret) {
                self.stop_media();
                self.phase = Phase::Finished;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn poll_voip_sync(&mut self) -> Result<bool> {
        for _ in 0..4 {
            let req = encode_voip_sync_request(
                &self.state,
                self.invite.room_id,
                self.invite.room_key,
                &self.sync_key,
                unix_ms()?,
            )?;
            let raw = match self.transport.call_legacy_rpc(
                &mut self.state,
                LegacyCallRoute::VoipSync,
                &req,
            ) {
                Ok(raw) => raw,
                Err(error) if error.is::<CallRpcNotSubmitted>() => return Ok(false),
                Err(error) => return Err(error),
            };
            let resp = decode_voip_sync_response(&raw)?;
            if self.trace {
                eprintln!(
                    "[wechat-call-legacy] voipsync ret={} room={} cmds={} cont={}",
                    resp.ret,
                    resp.room_id,
                    resp.commands.len(),
                    resp.continue_flag
                );
            }
            if is_legacy_room_closed(resp.ret) {
                return Ok(true);
            }
            ensure!(resp.ret == 0, "Legacy VoipSync rejected ({})", resp.ret);
            self.verify_room_echo(resp.room_id, resp.room_key)?;
            if let Some(incoming_key) = resp.sync_key_buf.as_deref() {
                self.sync_key = merge_voip_sync_key(&self.sync_key, incoming_key)?;
            }
            let mut terminal = false;
            for cmd in resp.commands {
                match cmd {
                    LegacySyncCommand::Status { username, status } => {
                        if self.trace {
                            eprintln!(
                                "[wechat-call-legacy] sync status own={} status={status:?}",
                                username == self.state.own_username
                            );
                        }
                        if username != self.state.own_username && status.is_terminal() {
                            terminal = true;
                        }
                    }
                    LegacySyncCommand::RelayData(relay) => {
                        self.adopt_relay_data(*relay);
                    }
                    LegacySyncCommand::OtherRelay { relay_type, data } => {
                        if self.trace {
                            eprintln!(
                                "[wechat-call-legacy] sync other relay type={relay_type} len={}",
                                data.len()
                            );
                        }
                    }
                    LegacySyncCommand::ClientStatus(bytes) => {
                        if self.trace {
                            eprintln!(
                                "[wechat-call-legacy] sync client status len={}",
                                bytes.len()
                            );
                        }
                    }
                    LegacySyncCommand::Other(id) => {
                        if self.trace {
                            eprintln!("[wechat-call-legacy] sync cmd_id={id}");
                        }
                    }
                }
            }
            if terminal {
                return Ok(true);
            }
            if resp.continue_flag == 0 {
                break;
            }
        }
        Ok(false)
    }

    fn drain_direct_commands(&self) {
        let pending: Vec<DirectCommand> = match self.worker.direct_commands.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => return,
        };
        for command in pending {
            if command.sets_camera {
                let _ = command
                    .reply
                    .send(Err(service_error(CallErrorCode::Unsupported)));
            } else {
                // Service already zeroes outgoing PCM when muted; acknowledge cleanly.
                let _ = command.reply.send(Ok(()));
            }
        }
    }

    fn drain_commands(&mut self, wait: Duration) -> Result<bool> {
        for index in 0..8 {
            let command =
                match self
                    .commands
                    .recv_timeout(if index == 0 { wait } else { Duration::ZERO })
                {
                    Ok(command) => self.mailbox.next(command),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => bail!("Legacy incoming mailbox closed"),
                };
            match command {
                Command::Cancel { result, .. } => {
                    let _ = result.send(Ok(IncomingCancellation::Ignored));
                }
                Command::Action {
                    request,
                    sink,
                    result,
                } => {
                    let verdict = self.perform_action(&request, sink);
                    let failed = verdict.is_err();
                    let ended = matches!(verdict, Ok(BackendOutcome::Ended));
                    let _ = result
                        .send(verdict.map_err(|_| service_error(CallErrorCode::OutcomeUnknown)));
                    if failed {
                        bail!("Legacy incoming owner action failed");
                    }
                    if ended {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(self.phase == Phase::Finished)
    }

    fn perform_action(
        &mut self,
        request: &BackendRequest,
        sink: BackendSink,
    ) -> Result<BackendOutcome> {
        ensure!(
            request.ticket.identity() == self.worker.identity
                && request.ticket.authority() == self.worker.lease.authority()
                && request.peer_id == self.request.notification.caller_username
                && self.phase == Phase::Acknowledged
                && self.worker.authorized(),
            "Legacy incoming winner mismatch"
        );
        match request.ticket.operation() {
            Operation::Answer => {
                ensure!(
                    sink.is_current() && !self.worker.stop.load(Ordering::Acquire),
                    "Legacy Answer admission revoked"
                );
                self.worker.muted.store(request.muted, Ordering::Release);
                self.transport.admission = ControlAdmission::Owner(sink.clone());
                self.sink = Some(sink);
                let req = encode_voip_answer_request(
                    &self.state,
                    self.invite.room_id,
                    self.invite.room_key,
                    LegacyAnswerChoice::Accept,
                    true,
                    &self.peer_id,
                    &DEFAULT_LINUX_CAP_INFO,
                    unix_ms()?,
                )?;
                let raw = self.transport.call_legacy_rpc(
                    &mut self.state,
                    LegacyCallRoute::VoipAnswer,
                    &req,
                )?;
                let resp = decode_voip_answer_response(&raw)?;
                if self.trace {
                    eprintln!(
                        "[wechat-call-legacy] voipanswer(accept) ret={} room={} member={} has_relay={}",
                        resp.ret,
                        resp.room_id,
                        resp.room_member_id,
                        resp.relay_data.is_some()
                    );
                }
                if is_legacy_room_closed(resp.ret) {
                    self.phase = Phase::Finished;
                    return Ok(BackendOutcome::Ended);
                }
                ensure!(resp.ret == 0, "Legacy VoipAnswer rejected ({})", resp.ret);
                self.verify_room_echo(resp.room_id, resp.room_key)?;
                if resp.room_member_id != 0 {
                    self.room_member_id = resp.room_member_id;
                }
                if let Some(relay) = resp.relay_data {
                    self.adopt_relay_data(relay);
                }
                if let Err(error) = self.register_member() {
                    let stale_binding = error
                        .downcast_ref::<CallServiceError>()
                        .is_some_and(|e| e.0 == CallErrorCode::Stale);
                    if stale_binding
                        && self.worker.authorized()
                        && self
                            .sink
                            .as_ref()
                            .is_some_and(BackendSink::lost_incoming_answer_owner)
                    {
                        self.worker.media_stop.store(true, Ordering::Release);
                        self.send_shutdown()?;
                        self.phase = Phase::Finished;
                        return Ok(BackendOutcome::Ended);
                    }
                    return Err(error);
                }
                self.phase = Phase::Joined;
                self.worker
                    .joined_commands_ready
                    .store(true, Ordering::Release);
                self.joined_at = Some(Instant::now());
                self.joined_deadline = Some(Instant::now() + self.inner.config.max_duration);
                self.maybe_start_media()?;
                if self.media.is_none() {
                    if self.poll_voip_sync()? {
                        self.phase = Phase::Finished;
                        return Ok(BackendOutcome::Ended);
                    }
                    self.maybe_start_media()?;
                }
                Ok(BackendOutcome::Admitted)
            }
            Operation::Reject => {
                ensure!(
                    sink.is_terminal_current(),
                    "Legacy Reject admission revoked"
                );
                self.transport.admission = ControlAdmission::Terminal(sink);
                let req = encode_voip_answer_request(
                    &self.state,
                    self.invite.room_id,
                    self.invite.room_key,
                    LegacyAnswerChoice::Reject,
                    true,
                    &[],
                    &[],
                    unix_ms()?,
                )?;
                let raw = self.transport.call_legacy_rpc(
                    &mut self.state,
                    LegacyCallRoute::VoipAnswer,
                    &req,
                )?;
                let resp = decode_voip_answer_response(&raw)?;
                if self.trace {
                    eprintln!("[wechat-call-legacy] voipanswer(reject) ret={}", resp.ret);
                }
                ensure!(
                    resp.ret == 0 || is_legacy_room_closed(resp.ret),
                    "Legacy VoipAnswer(reject) rejected ({})",
                    resp.ret
                );
                self.phase = Phase::Finished;
                Ok(BackendOutcome::Ended)
            }
            _ => bail!("Unsupported legacy incoming operation"),
        }
    }

    fn adopt_relay_data(&mut self, incoming: LegacyRelayData) {
        if self.trace {
            eprintln!(
                "[wechat-call-legacy] relay_data svr_addrs={} tcp_addrs={} enc_strategy={:?} key_len={:?} cap_len={:?}",
                incoming.voip_svr_addrs.len(),
                incoming.tcp_svr_addrs.len(),
                incoming.encrypt_strategy,
                incoming.encrypt_key.as_deref().map(Vec::len),
                incoming.cap_info.as_ref().map(Vec::len),
            );
        }
        match &mut self.relay_data {
            None => self.relay_data = Some(incoming),
            Some(existing) => {
                if !incoming.voip_svr_addrs.is_empty() {
                    existing.voip_svr_addrs = incoming.voip_svr_addrs;
                }
                if !incoming.punch_svr_addrs.is_empty() {
                    existing.punch_svr_addrs = incoming.punch_svr_addrs;
                }
                if !incoming.tcp_svr_addrs.is_empty() {
                    existing.tcp_svr_addrs = incoming.tcp_svr_addrs;
                }
                if incoming.encrypt_strategy.is_some_and(|v| v != 0) {
                    existing.encrypt_strategy = incoming.encrypt_strategy;
                }
                if incoming.encrypt_key.is_some() {
                    existing.encrypt_key = incoming.encrypt_key;
                }
                if incoming.client_head_signs.is_some() {
                    existing.client_head_signs = incoming.client_head_signs;
                }
                if incoming.cap_info.is_some() {
                    existing.cap_info = incoming.cap_info;
                }
            }
        }
    }

    fn maybe_start_media(&mut self) -> Result<()> {
        if self.media.is_some() {
            return Ok(());
        }
        let Some(relay) = self.relay_data.clone() else {
            return Ok(());
        };
        if relay.voip_svr_addrs.is_empty() {
            return Ok(());
        }
        if matches!(relay.encrypt_strategy, Some(5 | 6))
            && relay.encrypt_key.as_deref().is_none_or(|k| k.len() != 32)
        {
            return Ok(());
        }
        let sink = self.sink.clone().context("Legacy media owner missing")?;
        let audio = self
            .audio
            .take()
            .context("Legacy audio receiver consumed")?;
        let worker = self.worker.clone();
        let runtime = self.transport.runtime.clone();
        let room_id = self.invite.room_id;
        let room_key = self.invite.room_key;
        let own_member = u16::try_from(self.room_member_id)?;
        let idle_timeout = self.inner.config.peer_idle_timeout;
        self.media = Some(
            thread::Builder::new()
                .name("wechat-legacy-media".into())
                .spawn(move || {
                    let result = crate::calls::native::legacy_media::run_legacy_voice_media(
                        &worker,
                        &sink,
                        &runtime,
                        room_id,
                        room_key,
                        own_member,
                        relay,
                        audio,
                        idle_timeout,
                    );
                    worker.media_stop.store(true, Ordering::Release);
                    result
                })?,
        );
        Ok(())
    }

    fn send_shutdown(&mut self) -> Result<()> {
        let duration = self.joined_at.map_or(0, |start| {
            u32::try_from(start.elapsed().as_secs()).unwrap_or(u32::MAX)
        });
        let req = encode_voip_shutdown_request(
            &self.state,
            self.invite.room_id,
            self.invite.room_key,
            duration,
            unix_ms()?,
        )?;
        let raw =
            self.transport
                .call_legacy_rpc(&mut self.state, LegacyCallRoute::VoipShutDown, &req)?;
        let resp = decode_voip_shutdown_response(&raw)?;
        if self.trace {
            eprintln!("[wechat-call-legacy] voipshutdown ret={}", resp.ret);
        }
        ensure!(
            resp.ret == 0 || is_legacy_room_closed(resp.ret),
            "Legacy VoipShutDown rejected ({})",
            resp.ret
        );
        Ok(())
    }

    fn register_member(&self) -> Result<()> {
        self.mailbox.publish_member(self.room_member_id)?;
        self.core
            .call_service(&self.worker.lease.authority().account_id)?
            .set_incoming_member(
                self.worker.lease.authority(),
                &self.worker.identity,
                u64::from(self.invite.room_id),
                self.invite.room_key,
                self.room_member_id,
            )?;
        Ok(())
    }

    fn stop_media(&mut self) {
        self.worker.media_stop.store(true, Ordering::Release);
        if let Some(sink) = &self.sink {
            let _ = self.transport.runtime.block_on(sink.ending());
        }
        if let Some(handle) = self.media.take() {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if self.trace {
                        eprintln!("[wechat-call-legacy] media err: {error:#}");
                    }
                    let _ = record_media_failure(
                        &self.core,
                        &self.worker.lease.authority().account_id,
                        self.worker.identity.call_id(),
                        &self.worker,
                        &error,
                    );
                }
                Err(_) => {
                    let _ = self.core.store.put_runtime(
                        &self.worker.lease.authority().account_id,
                        &format!("call-media-error:{}", self.worker.identity.call_id()),
                        b"media_failed",
                    );
                }
            }
        }
    }
}

impl Drop for LegacyActor {
    fn drop(&mut self) {
        self.stop_media();
    }
}
