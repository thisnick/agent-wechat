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

