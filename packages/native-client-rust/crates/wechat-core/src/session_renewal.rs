//! Scheduled session renewal. Every connected account asks WeChat for a new
//! session with its saved login once per interval, through the same one-shot
//! renewal the daemon uses when WeChat rejects a session.
//!
//! The schedule is an operational sidecar record (`session-renewal`): when
//! WeChat issued the current session and, after renewals that didn't go
//! through, how many failed in a row and when to try again. A login or any
//! accepted renewal starts it over. Each worker keeps the next time to look in
//! memory, so the passes in between read nothing.
use super::*;
use std::sync::{atomic::AtomicU64, PoisonError};

/// Interval between scheduled renewals unless configured otherwise.
const DEFAULT_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// The shortest interval accepted.
const MIN_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Delay after a renewal that didn't go through. It doubles with each further
/// one in a row, up to [`MAX_RETRY_SECS`].
const FIRST_RETRY_SECS: i64 = 10 * 60;
const MAX_RETRY_SECS: i64 = 6 * 60 * 60;
/// When a renewal is due but can't run yet (the account is busy or not
/// connected), how long until the worker looks again.
const RECHECK_SECS: i64 = 60;
const SCHEDULE_KEY: &str = "session-renewal";

/// The `session-renewal` sidecar record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Schedule {
    /// When WeChat issued the current session (Unix seconds): a login or an
    /// accepted renewal.
    issued_at: i64,
    /// Scheduled renewals in a row that didn't go through since then.
    #[serde(default)]
    failures: u32,
    /// When to try again after the last of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_at: Option<i64>,
}

impl Schedule {
    fn issued(at: i64) -> Self {
        Self {
            issued_at: at,
            failures: 0,
            retry_at: None,
        }
    }

    fn due_at(&self, interval: i64) -> i64 {
        self.retry_at
            .unwrap_or_else(|| self.issued_at.saturating_add(interval))
    }
}

/// Seconds to wait after `failures` scheduled renewals in a row didn't go
/// through: 10 minutes after the first, twice as long after each further one,
/// and never more than 6 hours.
fn retry_delay(failures: u32) -> i64 {
    let doublings = failures.saturating_sub(1).min(16);
    FIRST_RETRY_SECS
        .saturating_mul(1 << doublings)
        .min(MAX_RETRY_SECS)
}

/// What one look at an account's renewal schedule found or did. Each `at` is
/// when to look again (Unix seconds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScheduleCheck {
    /// Scheduled renewal is turned off.
    Off,
    /// Nothing to do yet: the renewal isn't due, or the account isn't
    /// connected or has no saved login to renew with.
    Wait { at: i64 },
    /// A renewal is due, but a call, a send, a media job, another change or
    /// a request to WeChat is under way, and new keys would cut it off.
    Busy { at: i64 },
    /// WeChat issued a new session.
    Renewed { at: i64 },
    /// The renewal didn't go through. The account stays signed in.
    Failed {
        at: i64,
        outcome: RenewalOutcome,
        service_code: Option<i32>,
    },
}

/// Scheduled renewal's interval, and the session requests it waits for.
pub(crate) struct SessionRenewal {
    /// Seconds between scheduled renewals; 0 when turned off.
    interval_secs: AtomicU64,
    /// Session requests under way per account, the push session excepted.
    requests: Arc<Mutex<BTreeMap<String, usize>>>,
}

impl SessionRenewal {
    pub(crate) fn new() -> Self {
        Self {
            interval_secs: AtomicU64::new(DEFAULT_INTERVAL.as_secs()),
            requests: Arc::default(),
        }
    }

    /// Note a session request starting. The caller holds the account lock,
    /// which a renewal holds throughout, so none starts during a renewal.
    pub(crate) fn request_started(&self, account: &str) -> RequestUnderWay {
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        *requests.entry(account.to_owned()).or_default() += 1;
        RequestUnderWay {
            requests: self.requests.clone(),
            account: account.to_owned(),
        }
    }

    fn requests_under_way(&self, account: &str) -> bool {
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        requests.contains_key(account)
    }
}

/// A session request under way, until it is dropped.
pub(crate) struct RequestUnderWay {
    requests: Arc<Mutex<BTreeMap<String, usize>>>,
    account: String,
}

impl Drop for RequestUnderWay {
    fn drop(&mut self) {
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = requests.get_mut(&self.account) {
            *count -= 1;
            if *count == 0 {
                requests.remove(&self.account);
            }
        }
    }
}

/// A worker's copy of when to look at its account's renewal schedule next.
pub(crate) struct WorkerRenewal {
    next_check: i64,
    /// Checks in a row that failed with an error, for backing off.
    errors: u32,
}

impl WorkerRenewal {
    /// Read the schedule as the worker starts, so its passes read nothing
    /// until a renewal could be due.
    pub(crate) fn new(core: &Core, account: &str) -> Self {
        let next_check = match core.renewal_interval() {
            None => i64::MAX,
            // A missing or unreadable record is looked at on the first pass.
            Some(interval) => core
                .renewal_schedule(account)
                .ok()
                .flatten()
                .map_or(0, |schedule| schedule.due_at(interval)),
        };
        Self {
            next_check,
            errors: 0,
        }
    }
}

/// What a scheduled renewal holds while it replaces the session's keys, so
/// that no send, media job, download or other change starts on the old keys.
struct Quiet {
    _gates: Vec<tokio::sync::OwnedMutexGuard<()>>,
    _downloads: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl Core {
    /// The interval [`Core::configure_session_renewal`] starts with.
    pub const DEFAULT_SESSION_RENEWAL: Duration = DEFAULT_INTERVAL;

    /// Check a [`Core::configure_session_renewal`] interval without a core:
    /// it must be at least 5 minutes.
    pub fn check_session_renewal(interval: Option<Duration>) -> Result<()> {
        anyhow::ensure!(
            interval.is_none_or(|interval| interval >= MIN_INTERVAL),
            "the session renewal interval must be at least 5 minutes"
        );
        Ok(())
    }

    /// Ask WeChat for a new session for each connected account every
    /// `interval`, or never with `None`. The interval must be at least 5
    /// minutes. Call it before the account workers start.
    pub fn configure_session_renewal(&self, interval: Option<Duration>) -> Result<()> {
        Self::check_session_renewal(interval)?;
        let seconds = interval.map_or(0, |interval| interval.as_secs());
        let configured = &self.session_renewal.interval_secs;
        configured.store(seconds, Ordering::Release);
        Ok(())
    }

    fn renewal_interval(&self) -> Option<i64> {
        let seconds = self.session_renewal.interval_secs.load(Ordering::Acquire);
        (seconds > 0).then(|| i64::try_from(seconds).unwrap_or(i64::MAX))
    }

    /// The account's schedule, or `None` when it has none or one this version
    /// can't read.
    fn renewal_schedule(&self, account: &str) -> Result<Option<Schedule>> {
        let record = self.store.runtime(account, SCHEDULE_KEY)?;
        Ok(record.and_then(|bytes| serde_json::from_slice(&bytes).ok()))
    }

    fn save_renewal_schedule(&self, account: &str, schedule: &Schedule) -> Result<()> {
        self.store
            .put_runtime(account, SCHEDULE_KEY, &serde_json::to_vec(schedule)?)
    }

    /// Start the renewal schedule over from a session WeChat just issued.
    pub(crate) fn note_session_issued(&self, account: &str) -> Result<()> {
        self.save_renewal_schedule(account, &Schedule::issued(self.now_unix()))
    }

    /// One worker pass's part: look at the schedule if the worker's copy says
    /// it's time, and remember when to look next.
    pub(crate) async fn run_session_renewal(
        self: &Arc<Self>,
        account: &str,
        worker: &mut WorkerRenewal,
    ) {
        let now = self.now_unix();
        if now < worker.next_check {
            return;
        }
        let check = self.renew_session_if_due(account).await;
        worker.errors = if check.is_ok() {
            0
        } else {
            worker.errors.saturating_add(1)
        };
        worker.next_check = match check {
            Ok(ScheduleCheck::Off) => i64::MAX,
            Ok(
                ScheduleCheck::Wait { at }
                | ScheduleCheck::Busy { at }
                | ScheduleCheck::Renewed { at },
            ) => at,
            Ok(ScheduleCheck::Failed {
                at,
                outcome,
                service_code,
            }) => {
                let minutes = at.saturating_sub(now) / 60;
                eprintln!(
                    "[wechat-session] scheduled renewal not accepted ({outcome:?}, service code \
                     {service_code:?}); the account stays signed in and tries again in {minutes} \
                     minutes"
                );
                at
            }
            Err(error) => {
                // Back off as after a renewal that didn't go through, so an
                // error that persists is neither retried nor logged often.
                let at = now.saturating_add(retry_delay(worker.errors));
                eprintln!(
                    "[wechat-session] scheduled renewal check failed: {error:#}; checking again \
                     in {} minutes",
                    at.saturating_sub(now) / 60
                );
                at
            }
        };
    }

    /// Renew the account's session if its schedule says a renewal is due and
    /// nothing that new keys would cut off is under way.
    pub(crate) async fn renew_session_if_due(
        self: &Arc<Self>,
        account: &str,
    ) -> Result<ScheduleCheck> {
        let Some(interval) = self.renewal_interval() else {
            return Ok(ScheduleCheck::Off);
        };
        // Call maintenance clears calls and offers that have ended. It runs
        // before the account lock, since it may wait on call work.
        let calls = self.call_service(account)?;
        calls.current(account, "").await?;
        let _guard = self.lock_account(account).await?;
        let now = self.now_unix();
        let recheck = now.saturating_add(RECHECK_SECS);
        if !self.wants_connection(account)? {
            return Ok(ScheduleCheck::Wait { at: recheck });
        }
        let fence = match self.session_fence(account) {
            Ok(fence) => fence,
            // Signed out, or not signed in yet. A login starts the schedule
            // from then, so no renewal can be due before `now + interval`.
            Err(error) if codes::AUTH_REQUIRED.is(&error) => {
                return Ok(ScheduleCheck::Wait {
                    at: now.saturating_add(interval),
                });
            }
            Err(error) => return Err(error),
        };
        let Some(schedule) = self.renewal_schedule(account)? else {
            // A session issued before scheduled renewal: count from now.
            self.note_session_issued(account)?;
            return Ok(ScheduleCheck::Wait {
                at: now.saturating_add(interval),
            });
        };
        let due = schedule.due_at(interval);
        if now < due {
            return Ok(ScheduleCheck::Wait { at: due });
        }
        if self
            .session_state(account, &fence)?
            .auto_auth_key
            .is_empty()
        {
            return Ok(ScheduleCheck::Wait {
                at: now.saturating_add(interval),
            });
        }
        // New keys would cut off a call (one ringing included) or a request
        // to WeChat under way. A call that starts after this check can send
        // nothing until the renewal releases the account lock, and then
        // stops before reaching WeChat, as its authority was replaced.
        let quiet = if calls.engaged(account) || self.session_renewal.requests_under_way(account) {
            None
        } else {
            self.quiet_account(account)?
        };
        let Some(_quiet) = quiet else {
            return Ok(ScheduleCheck::Busy { at: recheck });
        };
        let renewal = self.renew_session_once(account, &fence, None).await;
        if renewal.outcome == RenewalOutcome::Accepted {
            return Ok(ScheduleCheck::Renewed {
                at: self.now_unix().saturating_add(interval),
            });
        }
        // A disconnect, a logout or a login during the round trip replaced
        // this session, and the schedule with it.
        if !self.wants_connection(account)?
            || self.session_fence(account).ok().as_ref() != Some(&fence)
        {
            return Ok(ScheduleCheck::Wait { at: recheck });
        }
        // WeChat refusing a scheduled renewal doesn't show that the session
        // lapsed; a rejected request does, and then it is renewed or signed
        // out as usual. Keep it signed in and back off. A renewal that never
        // left reached nobody, so it doesn't lengthen the wait.
        let failures = if renewal.outcome == RenewalOutcome::NotSent {
            schedule.failures
        } else {
            schedule.failures.saturating_add(1)
        };
        let at = now.saturating_add(retry_delay(failures.max(1)));
        let retry = Schedule {
            failures,
            retry_at: Some(at),
            ..schedule
        };
        self.save_renewal_schedule(account, &retry)?;
        Ok(ScheduleCheck::Failed {
            at,
            outcome: renewal.outcome,
            service_code: renewal.service_code,
        })
    }

    /// Whether the account is meant to be connected.
    fn wants_connection(&self, account: &str) -> Result<bool> {
        Ok(self.store.runtime(account, "desired")?.as_deref() == Some(b"connected"))
    }

    /// Take, without waiting, the gates of the account's sends, media jobs
    /// and other changes (Moments posts, Favorites, group and contact
    /// changes, transfers, forwards, sync replay) and all its download
    /// permits; `None` when one is held. A kind of change that has not run
    /// since start-up has no gate yet.
    fn quiet_account(&self, account: &str) -> Result<Option<Quiet>> {
        let mut gates = vec![self.text_send_gate(account)?, self.media_gate(account)?];
        gates.extend(
            self.operation_gates
                .lock()
                .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?
                .iter()
                .filter(|((owner, _), _)| owner == account)
                .map(|(_, gate)| gate.clone()),
        );
        let mut held = Vec::with_capacity(gates.len());
        for gate in gates {
            let Ok(guard) = gate.try_lock_owned() else {
                return Ok(None);
            };
            held.push(guard);
        }
        let downloads = self
            .media_downloads
            .lock()
            .map_err(|_| anyhow::anyhow!("media manager unavailable"))?
            .get(account)
            .cloned();
        let downloads = match downloads {
            Some(limit) => match limit.try_acquire_many_owned(ACCOUNT_DOWNLOADS) {
                Ok(permits) => Some(permits),
                Err(_) => return Ok(None),
            },
            None => None,
        };
        Ok(Some(Quiet {
            _gates: held,
            _downloads: downloads,
        }))
    }
}

#[cfg(test)]
#[path = "session_renewal_tests.rs"]
mod tests;
