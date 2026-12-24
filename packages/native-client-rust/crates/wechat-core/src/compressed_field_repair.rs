//! A one-time repair of compressed message fields that older versions saved
//! without their content size (see `wechat_profile::apply_compressed_field_sizes`).
//!
//! It runs once per profile in the background, after the account has connected
//! and caught up. Each pass holds the account's writer lock for a bounded
//! number of rows, and the task pauses in between, so messages keep arriving.
//! A marker then records the profile as done. The position isn't kept: after a
//! restart or a disconnect the repair starts again and skips what is done.
use super::*;
use wechat_profile::{CompressedFieldPosition, CompressedFieldRepair};

/// Runtime key set once the profile is done.
pub(super) const DONE_KEY: &str = "compressed-field-repair:done";
const PURPOSE: &str = "compressed-field-repair";
const UNREPAIRED: &str = "older messages not repaired";
/// Between two passes, for other work that waits for the writer lock. A pass
/// that saved something also changes the profile's generation, so a client that
/// marks a chat read needs time to read the new version and use it.
const PAUSE: Duration = Duration::from_millis(500);
/// After a pass that failed, for example because a database was busy.
const RETRY_AFTER: Duration = Duration::from_secs(60);
const MAX_FAILURES: u32 = 5;

/// An account's repair since this process started.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RepairState {
    Running,
    /// Done, or given up until the account connects again.
    Settled,
}

/// What one pass came to.
enum Pass {
    Saved(CompressedFieldRepair),
    /// The profile was done before.
    AlreadyDone,
    /// The account doesn't want a connection now, so it isn't ours to write.
    Paused,
}

impl Core {
    fn compressed_field_states(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, RepairState>> {
        self.compressed_field_repairs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Start the account's repair if this process hasn't yet and its history
    /// has caught up. Reads nothing once it has started.
    pub(super) fn start_compressed_field_repair(self: &Arc<Self>, account: &str) {
        if self.compressed_field_states().contains_key(account) {
            return;
        }
        let caught_up = self.store.runtime(account, "history-caught-up");
        if !matches!(caught_up, Ok(Some(_))) {
            return;
        }
        self.compressed_field_states()
            .insert(account.to_owned(), RepairState::Running);
        let core = self.clone();
        let account = account.to_owned();
        tokio::spawn(async move {
            let settled = core.repair_compressed_fields(&account, RETRY_AFTER).await;
            let mut states = core.compressed_field_states();
            if settled {
                states.insert(account, RepairState::Settled);
            } else {
                states.remove(&account);
            }
        });
    }

    /// A repair that gave up is tried again after the next connection.
    pub(super) fn recheck_compressed_fields(&self, account: &str) {
        let mut states = self.compressed_field_states();
        if states.get(account) == Some(&RepairState::Settled) {
            states.remove(account);
        }
    }

    /// Run passes until the profile is done. False when it stopped because
    /// the account no longer wants a connection.
    async fn repair_compressed_fields(
        self: &Arc<Self>,
        account: &str,
        retry_after: Duration,
    ) -> bool {
        let (mut position, mut failures) = (None, 0);
        let mut total = CompressedFieldRepair::default();
        loop {
            match self.compressed_field_pass(account, position.clone()).await {
                Ok(Pass::Saved(pass)) => {
                    failures = 0;
                    total.repaired += pass.repaired;
                    total.unreadable += pass.unreadable;
                    total.unknown_tables += pass.unknown_tables;
                    total.skipped_databases += pass.skipped_databases;
                    position = pass.next;
                    if position.is_none() {
                        self.finish_compressed_field_repair(account, &total);
                        return true;
                    }
                }
                Ok(Pass::AlreadyDone) => return true,
                Ok(Pass::Paused) => return false,
                Err(error) => {
                    // A profile this daemon only reads has nothing to repair.
                    if codes::PROFILE_WRITES_NOT_ENABLED.is_in(&error) {
                        return true;
                    }
                    self.log_failure(account, UNREPAIRED, &error);
                    failures += 1;
                    if failures == MAX_FAILURES {
                        return true;
                    }
                    tokio::time::sleep(retry_after).await;
                }
            }
            tokio::time::sleep(PAUSE).await;
        }
    }

    async fn compressed_field_pass(
        self: &Arc<Self>,
        account: &str,
        from: Option<CompressedFieldPosition>,
    ) -> Result<Pass> {
        let guard = self.lock_account(account).await?;
        let (core, account) = (self.clone(), account.to_owned());
        blocking(move || {
            let _guard = guard;
            core.repair_some_compressed_fields(&account, from.as_ref())
        })
        .await
    }

    /// One pass, under the account's writer lock.
    fn repair_some_compressed_fields(
        &self,
        account: &str,
        from: Option<&CompressedFieldPosition>,
    ) -> Result<Pass> {
        let connected = self.store.runtime(account, "desired")?.as_deref() == Some(b"connected")
            && self.store.runtime(account, "logged-out")?.is_none();
        if !connected || self.stopping.load(Ordering::SeqCst) {
            return Ok(Pass::Paused);
        }
        if self.store.runtime(account, DONE_KEY)?.is_some() {
            return Ok(Pass::AlreadyDone);
        }
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, PURPOSE)?;
        let pass = wechat_profile::apply_compressed_field_sizes(&location, &keys, from, &options)?;
        Ok(Pass::Saved(pass))
    }

    /// Report the repair, and mark the profile as done unless a database was
    /// left out. That one is tried again after the next start.
    fn finish_compressed_field_repair(&self, account: &str, total: &CompressedFieldRepair) {
        eprintln!(
            "[wechat-worker] older messages checked for the official client: {} fields saved \
             again, {} unreadable, {} chats with an unknown layout, {} databases not opened",
            total.repaired, total.unreadable, total.unknown_tables, total.skipped_databases
        );
        if total.skipped_databases > 0 {
            return;
        }
        if let Err(error) = self.store.put_runtime(account, DONE_KEY, b"1") {
            self.log_failure(account, UNREPAIRED, &error);
        }
    }
}

#[cfg(test)]
#[path = "compressed_field_repair_tests.rs"]
mod tests;
