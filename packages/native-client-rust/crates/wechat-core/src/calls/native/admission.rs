//! Whether a call request may still be submitted, and when a live-sync poll
//! stops waiting.
use super::*;
use crate::call_types::{CallParticipantStatus, CallParticipantStatusKind};

/// On a terminal roster, the peer left (`Left`) or is absent from the full list.
/// Busy, rejection, cancellation and unknown status codes do not establish a hangup.
/// An already-accepted local hangup also qualifies when both sides hang up together.
pub(super) fn peer_left(sink: &BackendSink, status: Option<u32>) -> bool {
    status.is_none_or(|code| {
        CallParticipantStatus::from_code(code).kind == CallParticipantStatusKind::Left
    }) && (sink.is_current() || sink.has_accepted_end())
}

/// Treat an audio-delivery rejection as a clean stop once the call has an
/// accepted local hangup or is already stopping under valid account authority.
pub(super) fn deliver_pcm(
    worker: &Worker,
    sink: &BackendSink,
    result: std::result::Result<(), CallServiceError>,
) -> Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(_)
            if worker.authorized()
                && (!worker.current()
                    || worker.stop.load(Ordering::Acquire)
                    || sink.has_accepted_end()) =>
        {
            worker.media_stop.store(true, Ordering::Release);
            Ok(())
        }
        Err(_) => Err(anyhow::anyhow!("Call audio receiver unavailable")),
    }
}

#[derive(Clone)]
pub(super) enum ControlAdmission {
    Owner(BackendSink),
    Incoming(crate::calls::notifications::IncomingGuard),
    Terminal(BackendSink),
}
impl ControlAdmission {
    fn nonterminal_current(&self) -> bool {
        match self {
            Self::Owner(sink) => sink.is_current(),
            Self::Incoming(guard) => guard.is_current(),
            Self::Terminal(_) => false,
        }
    }
    fn terminal_current(&self) -> bool {
        matches!(self, Self::Terminal(sink) if sink.is_terminal_current())
    }
}

/// Resolves when the worker stops, loses authority, reaches a joined call's
/// duration deadline, or (once joined) has `pending` commands to send, checked
/// every 20 ms. It yields once before resolving so a live-sync reply that is
/// already ready still wins.
pub(super) async fn live_sync_interrupt(worker: Arc<Worker>, pending: fn(&Worker) -> bool) {
    let mut stop_check = tokio::time::interval(Duration::from_millis(20));
    loop {
        stop_check.tick().await;
        if !worker.current()
            || worker.stop.load(Ordering::Acquire)
            || worker.duration_limit_due()
            || (worker.joined_commands_ready.load(Ordering::Acquire) && pending(&worker))
        {
            tokio::task::yield_now().await;
            return;
        }
    }
}

/// Unified internal route tag for both iLink (`CallHostRoute`) and legacy VoIP
/// (`LegacyCallRoute`) MMTLS exchanges carried through `FencedTransport`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AnyCallRoute {
    ILink(CallHostRoute),
    Legacy(wechat_protocol::calls::legacy::LegacyCallRoute),
}

impl AnyCallRoute {
    pub(super) const fn command(self) -> u16 {
        match self {
            Self::ILink(route) => route.command(),
            Self::Legacy(route) => route.command(),
        }
    }

    pub(super) fn is_teardown(self, request: &[u8]) -> Result<bool> {
        match self {
            Self::ILink(route) => is_teardown_request(route, request),
            Self::Legacy(route) => Ok(route.is_teardown()),
        }
    }

    pub(super) fn is_reject(self, request: &[u8]) -> Result<bool> {
        match self {
            Self::ILink(route) => is_reject_request(route, request),
            Self::Legacy(route) => route.is_reject_request(request),
        }
    }

    pub(super) const fn is_read_only_poll(self) -> bool {
        use wechat_protocol::calls::legacy::LegacyCallRoute;
        matches!(
            self,
            Self::ILink(CallHostRoute::LiveSync)
                | Self::Legacy(LegacyCallRoute::VoipSync | LegacyCallRoute::VoipHeartBeat)
        )
    }

    pub(super) const fn is_non_mutating(self) -> bool {
        matches!(self, Self::ILink(CallHostRoute::AppAuth)) || self.is_read_only_poll()
    }

    pub(super) const fn is_ilink(self, target: CallHostRoute) -> bool {
        match self {
            Self::ILink(route) => route as u8 == target as u8,
            Self::Legacy(_) => false,
        }
    }
}

/// Fence a call host exchange against `call_sessions` and, for mutating routes,
/// claim an immutable journal action before releasing the account writer lock.
/// Read-only polls and keepalives check active session state without consuming
/// the 4,096 permanent-action budget or growing `call_actions`.
pub(super) fn begin_journaled_action(
    core: &Core,
    account: &str,
    call_id: &str,
    ordinal_counter: &AtomicU64,
    route: AnyCallRoute,
    request: &[u8],
) -> Result<Option<String>> {
    if route.is_read_only_poll() {
        if !core.store.call_session_active(account, call_id)? {
            bail!(wechat_error::codes::CALL_NEEDS_REVIEW);
        }
        return Ok(None);
    }
    let ordinal = ordinal_counter.fetch_add(1, Ordering::AcqRel);
    ensure!(ordinal < 4096, "Call action budget exhausted");
    let action = ordinal.to_string();
    let digest = format!("{:x}", Sha256::digest(request));
    let sealed_request = core.vault.seal(
        account,
        &format!("call-request:{call_id}:{action}"),
        request,
    )?;
    ensure!(
        core.store.begin_call_action(
            account,
            call_id,
            &action,
            route.command(),
            &digest,
            &sealed_request
        )?,
        "Call action already spent"
    );
    Ok(Some(action))
}

/// Persist operational call host reply/diagnostic evidence independently of
/// account-state adoption so a valid reply survives a later writer failure.
pub(super) fn retain_host_result(
    account: &str,
    call_id: &str,
    core: &Core,
    action: &str,
    route: AnyCallRoute,
    result: &Result<Vec<u8>>,
    handed_off: bool,
) -> Result<()> {
    match result {
        Ok(reply) => {
            let label = format!("call-reply:{call_id}:{action}");
            let encrypted = core.vault.seal(account, &label, reply)?;
            core.store.finish_call_action(
                account,
                call_id,
                action,
                "received",
                Some(&encrypted),
            )?;
            Ok(())
        }
        Err(error) => {
            let local_stop = error.is::<CallRpcNotSubmitted>() && !handed_off;
            if local_stop {
                let diagnostic = serde_json::to_vec(&serde_json::json!({
                    "cgi": route.command(),
                    "stage": "presubmit",
                    "code": "admission_revoked",
                    "mayHaveSubmitted": false,
                }))?;
                core.store.put_runtime(
                    account,
                    &format!("call-host-diagnostic:{call_id}:{action}"),
                    &diagnostic,
                )?;
            }
            if let Some(error) =
                error.downcast_ref::<wechat_protocol::calls::host_transport::CallHostRpcError>()
            {
                let diagnostic = serde_json::to_vec(&serde_json::json!({
                    "cgi": route.command(),
                    "stage": error.stage.as_str(),
                    "code": error.code,
                    "value": error.value,
                    "cryptoStep": error.crypto_step,
                    "mayHaveSubmitted": handed_off || error.may_have_submitted(),
                }))?;
                core.store.put_runtime(
                    account,
                    &format!("call-host-diagnostic:{call_id}:{action}"),
                    &diagnostic,
                )?;
            }
            if local_stop {
                core.store
                    .finish_call_action_not_submitted(account, call_id, action)?;
                return Ok(());
            }
            core.store
                .finish_call_action(account, call_id, action, "needs_review", None)?;
            Ok(())
        }
    }
}

/// Whether a call request may still be submitted under `admission`. It is
/// checked before a request is prepared and again right before handoff.
pub(super) fn admission_open(
    worker: &Worker,
    admission: &ControlAdmission,
    teardown: bool,
    rejecting: bool,
) -> bool {
    let cancelled = worker
        .incoming
        .as_ref()
        .is_some_and(|mailbox| mailbox.cancellation_pending());
    if teardown {
        // The only teardown an unanswered offer sends is its ring-timeout Exit.
        // A Cancel that has already arrived ends the offer instead.
        return !(cancelled && matches!(admission, ControlAdmission::Incoming(_)));
    }
    if cancelled {
        return false;
    }
    if rejecting {
        return admission.terminal_current();
    }
    admission.nonterminal_current() && worker.authorized()
}

// A nonblocking socket that is full has not accepted the datagram.
// The caller owns pacing and decides which unsent packets are still useful.
pub(super) fn submitted(
    result: std::io::Result<usize>,
    len: usize,
    metrics: &MediaMetrics,
) -> Result<bool> {
    match result {
        Ok(written) if written == len => Ok(true),
        Ok(_) => bail!("Call UDP submission outcome unknown"),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
            metrics.tx_backpressure.fetch_add(1, Ordering::Relaxed);
            Ok(false)
        }
        Err(e) => Err(e.into()),
    }
}

#[test]
fn udp_send_classifies_backpressure_without_hiding_faults() {
    let metrics = MediaMetrics::default();
    let full = std::io::Error::from(std::io::ErrorKind::WouldBlock);
    assert!(!submitted(Err(full), 1234, &metrics).unwrap());
    #[cfg(windows)]
    {
        let wsa = std::io::Error::from_raw_os_error(10035);
        assert!(!submitted(Err(wsa), 1234, &metrics).unwrap());
    }
    assert!(submitted(Ok(1234), 1234, &metrics).unwrap());
    assert!(submitted(Ok(1), 1234, &metrics).is_err());
    let reset = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
    let fatal = submitted(Err(reset), 1234, &metrics).unwrap_err();
    assert_eq!(
        fatal.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::ConnectionReset
    );
    assert_eq!(
        metrics.tx_backpressure.load(Ordering::Relaxed),
        if cfg!(windows) { 2 } else { 1 }
    );
}
