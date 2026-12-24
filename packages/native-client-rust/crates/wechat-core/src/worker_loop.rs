//! An account's worker loop: it waits for its next tick or a wake, checks that
//! the account still wants a connection, runs the tick and schedules the next
//! one.
use super::*;

/// What a tick reports for scheduling the next one.
pub(super) struct TickOutcome {
    pub(super) push_connected: bool,
    pub(super) heartbeat_interval: Option<u64>,
    pub(super) retry_delay: Option<u64>,
}

fn poll_heartbeat_due(next_poll_heartbeat: Option<Instant>, now: Instant) -> bool {
    next_poll_heartbeat.is_none_or(|deadline| now >= deadline)
}

fn next_worker_tick_schedule(
    outcome: TickOutcome,
    next_poll_heartbeat: Option<Instant>,
    now: Instant,
) -> (u64, Option<Instant>) {
    if outcome.push_connected {
        return (outcome.retry_delay.map_or(5, |retry| retry.min(5)), None);
    }
    if let Some(interval) = outcome.heartbeat_interval {
        let next_deadline = now + Duration::from_secs(interval);
        let delay = outcome
            .retry_delay
            .map_or(interval, |retry| retry.min(interval));
        return (delay, Some(next_deadline));
    }
    let remaining = next_poll_heartbeat
        .map(|deadline| {
            deadline
                .saturating_duration_since(now)
                .as_secs()
                .clamp(1, 30)
        })
        .unwrap_or(5);
    let delay = outcome
        .retry_delay
        .map_or(remaining, |retry| retry.min(remaining));
    (delay, next_poll_heartbeat)
}

/// When an account's worker runs its next pass.
pub(super) struct WorkerSchedule {
    /// Seconds to wait before the next pass, unless the account is woken.
    pub(super) delay: u64,
    next_poll_heartbeat: Option<Instant>,
    /// When to look at the account's session renewal schedule next.
    renewal: session_auth::WorkerRenewal,
}

impl WorkerSchedule {
    /// A starting worker's schedule: its first pass comes a second later.
    pub(super) fn new(core: &Core, account: &str) -> Self {
        Self {
            delay: 1,
            next_poll_heartbeat: None,
            renewal: session_auth::WorkerRenewal::new(core, account),
        }
    }
}

impl Core {
    /// Start the account's worker loop.
    pub(super) fn spawn_account_worker(self: &Arc<Self>, account: String) {
        // Fetch the contact label list once per worker start, as the official
        // client does at initialization; it runs on the first connected tick.
        self.queue_contact_label_refresh(&account);
        let core = self.clone();
        let waker = self.account_waker(&account);
        tokio::spawn(async move {
            let _running = core.loop_running(crate::LoopKind::Worker);
            let mut schedule = WorkerSchedule::new(&core, &account);
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(schedule.delay)) => {}
                    _ = waker.notified() => {}
                }
                if !core
                    .worker_pass(&account, &mut schedule, &Instant::now)
                    .await
                {
                    break;
                }
            }
            core.drop_contact_label_refresh(&account);
        });
    }

    /// One pass of the account's worker loop, reading the time from `now`.
    /// False when the worker should stop.
    pub(super) async fn worker_pass(
        self: &Arc<Self>,
        account: &str,
        schedule: &mut WorkerSchedule,
        now: &(dyn Fn() -> Instant + Sync),
    ) -> bool {
        let _pass = self.loop_pass(crate::LoopKind::Worker);
        if self.stopping.load(Ordering::SeqCst) || self.store.account(account).is_err() {
            return false;
        }
        let desired = self.store.runtime(account, "desired").ok().flatten();
        let auto_disabled = self
            .store
            .runtime(account, "auto-connect")
            .ok()
            .flatten()
            .as_deref()
            == Some(b"0")
            && self
                .store
                .runtime(account, "validated-generation")
                .ok()
                .flatten()
                .as_deref()
                != Some(self.ownership_generation.as_bytes());
        if desired.as_deref() != Some(b"connected") || auto_disabled {
            self.recheck_compressed_fields(account);
            schedule.next_poll_heartbeat = None;
            schedule.delay = 2;
            return true;
        }
        let _ = self.recover_read_projections(account).await;
        self.run_session_renewal(account, &mut schedule.renewal)
            .await;
        let allow_poll_heartbeat = poll_heartbeat_due(schedule.next_poll_heartbeat, now());
        match self
            .tick_with_poll_heartbeat(account, allow_poll_heartbeat)
            .await
        {
            Ok(outcome) => {
                let (delay, deadline) =
                    next_worker_tick_schedule(outcome, schedule.next_poll_heartbeat, now());
                schedule.delay = delay;
                schedule.next_poll_heartbeat = deadline;
                self.start_compressed_field_repair(account);
            }
            Err(error) => {
                self.count_sync(crate::SyncWork::WorkerPassFailed {
                    push_connected: self.push_connected(account),
                    code: wechat_error::ErrorCode::of(&error).map(|code| code.as_str()),
                });
                self.log_failure(account, "worker pass stopped", &error);
                let (code, state) = if authentication_required(&error) {
                    ("auth_required", crate::ConnectionState::AuthRequired)
                } else {
                    (
                        "connection_unavailable",
                        crate::ConnectionState::ConnectionUnavailable,
                    )
                };
                let event = crate::AccountConnectionEvent {
                    authentication: None,
                    renewal: None,
                    service_code: None,
                    source: None,
                    state,
                };
                let _ = self.store.append_event_once(
                    account,
                    &format!("worker:{code}:{}", wechat_store::unix_seconds() / 60),
                    &event,
                );
                schedule.next_poll_heartbeat = None;
                schedule.delay = (schedule.delay * 2).clamp(5, 60);
            }
        }
        true
    }
}

#[cfg(test)]
#[path = "worker_loop_tests.rs"]
mod tests;
