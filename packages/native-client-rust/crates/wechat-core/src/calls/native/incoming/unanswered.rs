//! An acknowledged offer that nobody has answered yet. The actor waits for an
//! owner's accepted Answer or Reject to arrive, holds the offer across a brief
//! listener reconnect gap up to `UNREADY_GRACE`, and at the ring limit ends the
//! offer as the official client does (AcceptTimeout): one Exit with reason 4
//! and talk_fail set, never Reject and no ACK update.
use super::*;
use crate::calls::notifications::IncomingRing;

/// How long the actor waits for an owner's accepted action before looking again.
const CLAIM_WAIT: Duration = Duration::from_millis(20);

/// How long an acknowledged incoming offer waits for a ready listener to return
/// (for example during a WebSocket reconnect) before ending locally without
/// sending Reject, Exit or VoipShutDown. Never extends past the ring limit.
pub(in crate::calls::native) const UNREADY_GRACE: Duration = Duration::from_secs(5);

#[derive(Default)]
enum GraceState {
    #[default]
    Ready,
    Since(Instant),
    #[cfg(test)]
    Expired,
}

/// Tracks a contiguous period with no ready listener for one acknowledged offer.
#[derive(Default)]
pub(in crate::calls::native) struct UnreadyGrace {
    state: Mutex<GraceState>,
}

impl UnreadyGrace {
    /// Reset the grace window when a ready listener or claiming owner is present.
    pub(in crate::calls::native) fn clear(&self) {
        if let Ok(mut state) = self.state.lock() {
            *state = GraceState::Ready;
        }
    }

    /// Record that no listener is ready right now. Returns the remaining grace
    /// window, or `None` once `UNREADY_GRACE` has elapsed since the gap began.
    pub(in crate::calls::native) fn observe_unready(&self) -> Option<Duration> {
        let now = Instant::now();
        let Ok(mut state) = self.state.lock() else {
            return None;
        };
        match *state {
            GraceState::Ready => {
                *state = GraceState::Since(now);
                Some(UNREADY_GRACE)
            }
            GraceState::Since(started) => UNREADY_GRACE
                .checked_sub(now.saturating_duration_since(started))
                .filter(|remaining| !remaining.is_zero()),
            #[cfg(test)]
            GraceState::Expired => None,
        }
    }

    #[cfg(test)]
    pub(in crate::calls::native) fn active(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|state| matches!(*state, GraceState::Since(_)))
    }

    #[cfg(test)]
    pub(in crate::calls::native) fn expire(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if !matches!(*state, GraceState::Since(_)) {
            return false;
        }
        *state = GraceState::Expired;
        true
    }
}

/// What the actor does next with an unanswered offer.
pub(super) enum Unanswered {
    /// Still ringing: poll for remote changes.
    Poll,
    /// Look again: an owner's accepted action is on its way, or we are waiting
    /// within the listener reconnect grace window without starting a new poll.
    Wait,
    /// The offer is over.
    Ended,
}

impl Actor {
    /// Give the offered client up to `FIRST_ANSWER_WINDOW` to answer before the
    /// first blocking `LiveSync` poll starts, while still applying commands,
    /// ring expiry, stop requests, and `UNREADY_GRACE` from the moment a gap
    /// begins. Returns `Ok(true)` when the offer has ended.
    pub(super) fn wait_first_answer_window(&mut self) -> Result<bool> {
        let deadline = Instant::now() + FIRST_ANSWER_WINDOW;
        loop {
            if self.drain_commands()? {
                return Ok(true);
            }
            if self.phase() != IncomingPhase::Acknowledged {
                return Ok(false);
            }
            if self.awaiting_reject() {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            match self.unanswered()? {
                Unanswered::Poll => {
                    if self.wait_for_commands(remaining.min(CLAIM_WAIT))? {
                        return Ok(true);
                    }
                }
                Unanswered::Wait => {}
                Unanswered::Ended => return Ok(true),
            }
        }
    }

    /// Decide once, from the service's single reading, what an unanswered offer
    /// does before its next poll. If no listener is ready, wait up to
    /// `UNREADY_GRACE` from when the gap is first seen without starting a new
    /// poll; if no listener returns in time, end locally with neither a Reject
    /// nor an Exit. Expired, Cancel, revoked authority and stop requests still
    /// win immediately.
    pub(super) fn unanswered(&mut self) -> Result<Unanswered> {
        ensure!(
            self.worker.authorized(),
            "Incoming account authority revoked"
        );
        let stopping =
            self.worker.stop.load(Ordering::Acquire) || self.core.stopping.load(Ordering::Acquire);
        match ring_state(&self.core, &self.worker) {
            IncomingRing::Ringing if !stopping => {
                self.mailbox.unready_grace.clear();
                Ok(Unanswered::Poll)
            }
            IncomingRing::Unready if !stopping => {
                let Some(remaining) = self.mailbox.unready_grace.observe_unready() else {
                    bail!("Unowned incoming admission expired");
                };
                Ok(if self.wait_for_commands(remaining.min(CLAIM_WAIT))? {
                    Unanswered::Ended
                } else {
                    Unanswered::Wait
                })
            }
            IncomingRing::Claimed if !stopping => {
                self.mailbox.unready_grace.clear();
                Ok(if self.wait_for_commands(CLAIM_WAIT)? {
                    Unanswered::Ended
                } else {
                    Unanswered::Wait
                })
            }
            IncomingRing::Expired => self.accept_timeout(),
            IncomingRing::Ringing
            | IncomingRing::Unready
            | IncomingRing::Claimed
            | IncomingRing::Revoked => bail!("Unowned incoming admission expired"),
        }
    }
    /// A poll was refused before submission (for example because readiness
    /// dropped right at handoff, or the ring limit passed). Re-evaluate the
    /// unanswered state: `Some(true)` when the offer ended, `Some(false)` to
    /// keep looping (either waiting in grace or retrying once ready again),
    /// `None` if no longer an unanswered incoming offer.
    pub(super) fn unanswered_after_unsent_poll(&mut self) -> Result<Option<bool>> {
        if self.phase() != IncomingPhase::Acknowledged
            || !matches!(self.transport.admission, ControlAdmission::Incoming(_))
        {
            return Ok(None);
        }
        Ok(match self.unanswered()? {
            Unanswered::Poll | Unanswered::Wait => Some(false),
            Unanswered::Ended => Some(true),
        })
    }
    /// The ring limit passed. A Cancel or owner action that already arrived is
    /// applied first; otherwise send the AcceptTimeout Exit once and end. The
    /// transport refuses the Exit if a Cancel arrives before handoff, and records
    /// it as a call action: a failed or uncertain Exit is kept for review and the
    /// call still ends locally.
    fn accept_timeout(&mut self) -> Result<Unanswered> {
        if self.drain_commands()? {
            return Ok(Unanswered::Ended);
        }
        if self.phase() != IncomingPhase::Acknowledged {
            return Ok(Unanswered::Wait);
        }
        self.stop_media();
        let tasks = self.tasks.next()?;
        let session = self.session.as_mut().context("Missing incoming session")?;
        let result =
            session.accept_timeout(&self.transport, &mut self.state, self.authority, tasks);
        let account = &self.worker.lease.authority().account_id;
        let result = self.inner.invalidate_app_session_on_error(account, result);
        if result
            .as_ref()
            .is_err_and(|error| error.is::<CallRpcNotSubmitted>())
            && self.drain_commands()?
        {
            return Ok(Unanswered::Ended);
        }
        result.map(|()| Unanswered::Ended)
    }
    /// An owner's Reject was accepted and is on its way to this actor.
    pub(super) fn awaiting_reject(&self) -> bool {
        self.phase() == IncomingPhase::Acknowledged
            && self.worker.authorized()
            && !self.worker.stop.load(Ordering::Acquire)
            && !self.mailbox.cancellation_pending()
            && self
                .core
                .call_service(&self.worker.lease.authority().account_id)
                .is_ok_and(|service| {
                    service.pending_incoming_reject(
                        self.worker.lease.authority(),
                        &self.worker.identity,
                    )
                })
    }
}

/// The service's decision for this actor's offer.
pub(super) fn ring_state(core: &Arc<Core>, worker: &Worker) -> IncomingRing {
    let authority = worker.lease.authority();
    core.call_service(&authority.account_id)
        .map_or(IncomingRing::Revoked, |service| {
            service.incoming_ring(authority, &worker.identity)
        })
}

/// Whether the ringing relay pre-connect thread may keep running for an
/// unanswered offer. Tolerates `IncomingRing::Unready` while `UNREADY_GRACE`
/// has not elapsed so a brief listener reconnect keeps the warm relay
/// handshake, and stops immediately once grace expires or on Cancel, Expired,
/// Revoked, stop, core shutdown, or revoked authority.
pub(super) fn preconnect_admitted(core: &Weak<Core>, worker: &Worker, mailbox: &Mailbox) -> bool {
    if !worker.authorized() || worker.stop.load(Ordering::Acquire) || mailbox.cancellation_pending()
    {
        return false;
    }
    core.upgrade().is_some_and(|core| {
        !core.stopping.load(Ordering::Acquire)
            && match ring_state(&core, worker) {
                IncomingRing::Ringing | IncomingRing::Claimed => true,
                IncomingRing::Unready => mailbox.unready_grace.observe_unready().is_some(),
                IncomingRing::Expired | IncomingRing::Revoked => false,
            }
    })
}

impl Mailbox {
    /// Resolves when an answer is queued for this ringing offer, or when the
    /// offer needs the actor before the poll returns (checked every 20 ms): its
    /// ring limit passed, an owner claimed it, it was cancelled or revoked, a
    /// stop was requested, or no listener has been ready for `UNREADY_GRACE`.
    /// While a listener reconnects within `UNREADY_GRACE`, the poll continues
    /// uninterrupted and returning to `Ringing` resets the grace. It yields
    /// once so a reply that is already ready wins.
    pub(in crate::calls::native) async fn interrupted(
        self: Arc<Self>,
        core: Weak<Core>,
        worker: Arc<Worker>,
    ) {
        let mut check = tokio::time::interval(Duration::from_millis(20));
        loop {
            tokio::select! {
                () = self.answer_queued.notified() => break,
                _ = check.tick() => {
                    let quiet = worker.authorized()
                        && !worker.stop.load(Ordering::Acquire)
                        && !self.cancellation_pending()
                        && core.upgrade().is_some_and(|core| {
                            !core.stopping.load(Ordering::Acquire)
                                && match ring_state(&core, &worker) {
                                    IncomingRing::Ringing => {
                                        self.unready_grace.clear();
                                        true
                                    }
                                    IncomingRing::Unready => {
                                        self.unready_grace.observe_unready().is_some()
                                    }
                                    IncomingRing::Claimed
                                    | IncomingRing::Expired
                                    | IncomingRing::Revoked => false,
                                }
                        });
                    if !quiet {
                        break;
                    }
                }
            }
        }
        tokio::task::yield_now().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unready_grace_preserves_start_resets_on_clear_and_expires() {
        let grace = UnreadyGrace::default();
        assert!(!grace.active());
        assert!(!grace.expire());

        let first = grace
            .observe_unready()
            .expect("first observation enters grace");
        assert_eq!(first, UNREADY_GRACE);
        assert!(grace.active());

        // Subsequent observations do not reset the original start instant.
        let started_before = match *grace.state.lock().unwrap() {
            GraceState::Since(started) => started,
            _ => panic!("expected GraceState::Since"),
        };
        let second = grace.observe_unready().expect("still within grace");
        assert!(second <= UNREADY_GRACE);
        let started_after = match *grace.state.lock().unwrap() {
            GraceState::Since(started) => started,
            _ => panic!("expected GraceState::Since"),
        };
        assert_eq!(started_before, started_after);

        // Expiring yields None until clear() resets back to Ready.
        assert!(grace.expire());
        assert!(!grace.active());
        assert!(grace.observe_unready().is_none());

        grace.clear();
        assert!(!grace.active());
        assert_eq!(grace.observe_unready(), Some(UNREADY_GRACE));
        assert!(grace.active());
    }
}
