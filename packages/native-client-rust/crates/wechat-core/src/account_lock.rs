//! The account writer lock: one per account, held by whatever changes the
//! account's profile or sidecar. Each acquisition is counted in memory under
//! the source location that took the lock, so tests can check which code took
//! it and how often (#960).
use crate::Core;
use anyhow::Result;
use std::{
    collections::BTreeMap,
    future::Future,
    panic::Location,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use wechat_store::EventCounts;

/// The source location that took an account lock.
pub(crate) type Caller = &'static Location<'static>;

/// Account lock acquisitions, counted by caller.
#[derive(Default)]
pub(crate) struct AccountLockCounts {
    acquisitions: EventCounts<Caller>,
    /// The caller that last took each account's lock. The lock admits one
    /// holder at a time, so while it is held this is the holder.
    last: Mutex<BTreeMap<String, Caller>>,
}
impl AccountLockCounts {
    fn acquired(&self, account: &str, caller: Caller) {
        self.acquisitions.record(caller);
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        match last.get_mut(account) {
            Some(slot) => *slot = caller,
            None => {
                last.insert(account.to_owned(), caller);
            }
        }
    }
}

/// One account's writer lock, looked up once. A caller that keeps it waits on
/// the same lock even if the account is removed meanwhile.
pub(crate) struct AccountGate {
    mutex: Arc<AsyncMutex<()>>,
    account: String,
    counts: Arc<AccountLockCounts>,
}
impl AccountGate {
    /// Wait for the lock.
    #[track_caller]
    pub(crate) fn lock(&self) -> impl Future<Output = OwnedMutexGuard<()>> + Send + '_ {
        self.lock_for(Location::caller())
    }

    /// Take the lock if no one holds it.
    #[track_caller]
    pub(crate) fn try_lock(&self) -> Option<OwnedMutexGuard<()>> {
        let guard = self.mutex.clone().try_lock_owned().ok()?;
        self.counts.acquired(&self.account, Location::caller());
        Some(guard)
    }

    async fn lock_for(&self, caller: Caller) -> OwnedMutexGuard<()> {
        let guard = self.mutex.clone().lock_owned().await;
        self.counts.acquired(&self.account, caller);
        guard
    }
}

impl Core {
    /// The account's writer lock. Fails when the account is not registered.
    pub(crate) fn gate(&self, account: &str) -> Result<AccountGate> {
        self.store.account(account)?;
        let mutex = self
            .gates
            .lock()
            .map_err(|_| anyhow::anyhow!("account manager unavailable"))?
            .entry(account.into())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone();
        Ok(AccountGate {
            mutex,
            account: account.into(),
            counts: self.account_lock_counts.clone(),
        })
    }

    /// Wait for the account's writer lock. The acquisition is counted under
    /// the caller's source location.
    #[track_caller]
    pub fn lock_account<'a>(
        &'a self,
        account: &'a str,
    ) -> impl Future<Output = Result<OwnedMutexGuard<()>>> + Send + 'a {
        let caller = Location::caller();
        async move { Ok(self.gate(account)?.lock_for(caller).await) }
    }
}

#[cfg(test)]
impl Core {
    /// Every account lock acquisition so far, by caller.
    pub(crate) fn account_lock_acquisitions(&self) -> BTreeMap<Caller, u64> {
        self.account_lock_counts.acquisitions.snapshot()
    }

    /// The account lock acquisitions made since `before`, by caller.
    pub(crate) fn account_lock_acquisitions_since(
        &self,
        before: &BTreeMap<Caller, u64>,
    ) -> BTreeMap<Caller, u64> {
        let mut since = self.account_lock_acquisitions();
        since.retain(|caller, count| {
            *count -= before.get(caller).copied().unwrap_or_default();
            *count > 0
        });
        since
    }

    /// Try the account's writer lock as another task would, without touching
    /// the store. `None` when it was free; otherwise which caller holds it
    /// and how often that caller has taken it.
    pub(crate) fn account_lock_holder(&self, account: &str) -> Option<String> {
        // A lock that was never created has never been taken.
        let mutex = self
            .gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(account)
            .cloned()?;
        if mutex.try_lock().is_ok() {
            return None;
        }
        let holder = self
            .account_lock_counts
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(account)
            .copied();
        Some(match holder {
            Some(holder) => format!(
                "held by {holder}, which has taken it {} time(s)",
                self.account_lock_acquisitions()
                    .get(holder)
                    .copied()
                    .unwrap_or_default()
            ),
            None => "held without a counted acquisition".to_owned(),
        })
    }
}

/// `file:line:column ×count` for each caller, for a test's failure message.
#[cfg(test)]
pub(crate) fn describe_acquisitions(counts: &BTreeMap<Caller, u64>) -> String {
    counts
        .iter()
        .map(|(caller, count)| format!("{caller} ×{count}"))
        .collect::<Vec<_>>()
        .join(", ")
}
