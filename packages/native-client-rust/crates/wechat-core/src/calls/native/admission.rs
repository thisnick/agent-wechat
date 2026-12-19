//! Whether a call request may still be submitted, and when a live-sync poll
//! stops waiting.
use super::*;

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

/// Resolves when the worker stops, loses authority, or (once joined) has
/// `pending` commands to send, checked every 20 ms. It yields once before
/// resolving so a live-sync reply that is already ready still wins.
pub(super) async fn live_sync_interrupt(worker: Arc<Worker>, pending: fn(&Worker) -> bool) {
    let mut stop_check = tokio::time::interval(Duration::from_millis(20));
    loop {
        stop_check.tick().await;
        if !worker.current()
            || worker.stop.load(Ordering::Acquire)
            || (worker.joined_commands_ready.load(Ordering::Acquire) && pending(&worker))
        {
            tokio::task::yield_now().await;
            return;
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
