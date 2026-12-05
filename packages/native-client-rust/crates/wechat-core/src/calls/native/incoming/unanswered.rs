//! An acknowledged offer that nobody has answered yet. The actor waits for an
//! owner's accepted Answer or Reject to arrive, and at the ring limit ends the
//! offer as the official client does (AcceptTimeout): one Exit with reason 4
//! and talk_fail set, never Reject and no ACK update.
use super::*;
use crate::calls::notifications::IncomingRing;

/// How long the actor waits for an owner's accepted action before looking again.
const CLAIM_WAIT: Duration = Duration::from_millis(20);

/// What the actor does next with an unanswered offer.
pub(super) enum Unanswered {
    /// Still ringing: poll for remote changes.
    Poll,
    /// Look again: an owner's accepted action is on its way or was just applied.
    Wait,
    /// The offer is over.
    Ended,
}

impl Actor {
    /// Decide once, from the service's single reading, what an unanswered offer
    /// does before its next poll. This is also where readiness is checked:
    /// listeners that are gone between polls grant neither a Reject nor an Exit,
    /// and neither does a stop request before the ring limit.
    pub(super) fn unanswered(&mut self) -> Result<Unanswered> {
        ensure!(
            self.worker.authorized(),
            "Incoming account authority revoked"
        );
        let stopping = self.worker.stop.load(Ordering::Acquire);
        match ring_state(&self.core, &self.worker) {
            IncomingRing::Ringing if !stopping => Ok(Unanswered::Poll),
            IncomingRing::Claimed if !stopping => Ok(if self.wait_for_commands(CLAIM_WAIT)? {
                Unanswered::Ended
            } else {
                Unanswered::Wait
            }),
            IncomingRing::Expired => self.accept_timeout(),
            IncomingRing::Ringing
            | IncomingRing::Unready
            | IncomingRing::Claimed
            | IncomingRing::Revoked => bail!("Unowned incoming admission expired"),
        }
    }
    /// A poll was refused before submission. If the offer's admission lapsed at
    /// the ring limit after this loop's decision, decide again: `Some(true)` when
    /// the offer ended, `Some(false)` to keep looping, `None` otherwise.
    pub(super) fn unanswered_after_unsent_poll(&mut self) -> Result<Option<bool>> {
        if self.phase() != IncomingPhase::Acknowledged
            || !matches!(self.transport.admission, ControlAdmission::Incoming(_))
        {
            return Ok(None);
        }
        Ok(match self.unanswered()? {
            Unanswered::Poll => None,
            Unanswered::Wait => Some(false),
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
fn ring_state(core: &Arc<Core>, worker: &Worker) -> IncomingRing {
    let authority = worker.lease.authority();
    core.call_service(&authority.account_id)
        .map_or(IncomingRing::Revoked, |service| {
            service.incoming_ring(authority, &worker.identity)
        })
}

impl Mailbox {
    /// Resolves when an answer is queued for this ringing offer, or when the
    /// offer needs the actor before the poll returns (checked every 20 ms): its
    /// ring limit passed, an owner claimed it, it was cancelled or revoked, or a
    /// stop was requested. A listener that is briefly not ready does not
    /// interrupt the poll; that is checked between polls. It yields once so a
    /// reply that is already ready wins.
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
                        && core.upgrade().is_some_and(|core| matches!(
                            ring_state(&core, &worker),
                            IncomingRing::Ringing | IncomingRing::Unready
                        ));
                    if !quiet {
                        break;
                    }
                }
            }
        }
        tokio::task::yield_now().await;
    }
}
