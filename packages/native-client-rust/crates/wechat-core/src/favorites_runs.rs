//! When Favorites sync runs: one run per account at a time, the run asked for
//! meanwhile, the latest usage and whether the server asked for a security
//! check, all in memory only.
use super::*;

/// What Favorites sync keeps in memory per account: whether a run is going,
/// the run asked for meanwhile, the latest usage and whether the server asked
/// for a security check (none of it persisted).
#[derive(Default)]
pub(crate) struct FavoritesMemory {
    pub(super) accounts: BTreeMap<String, AccountFavorites>,
}

#[derive(Default)]
pub(super) struct AccountFavorites {
    pub(super) running: bool,
    pub(super) queued: Option<FavoriteSyncScene>,
    pub(super) usage: Option<FavoriteUsage>,
    /// The last detail read was refused until a security check on the phone.
    pub(super) security_check: bool,
}

/// The scene of one run standing in for two requests: a `login` or
/// `notified` run is kept over an `opened` one, which may read less.
fn merged(earlier: FavoriteSyncScene, later: FavoriteSyncScene) -> FavoriteSyncScene {
    if later == FavoriteSyncScene::Opened {
        earlier
    } else {
        later
    }
}

/// Clears an account's run state if its run task ends without doing so
/// itself, for example by a panic or when the runtime cancels it, so later
/// requests can start runs again.
pub(super) struct FavoritesRunGuard {
    core: Arc<Core>,
    account: String,
    armed: bool,
}

impl FavoritesRunGuard {
    /// The run ended normally and cleared its state itself.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for FavoritesRunGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut memory = self
            .core
            .favorite_runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = memory.accounts.get_mut(&self.account) {
            entry.running = false;
            entry.queued = None;
        }
    }
}

impl Core {
    /// Start a Favorites sync of `account` in the background, unless the
    /// account is not connected or the upstream is the simulator. A request
    /// made while a run is going is merged into one more run after it.
    pub(crate) fn start_favorites_sync(self: &Arc<Self>, account: &str, scene: FavoriteSyncScene) {
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator
            || !self.push_connected(account)
        {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        {
            let Ok(mut memory) = self.favorite_runs.lock() else {
                return;
            };
            let entry = memory.accounts.entry(account.to_owned()).or_default();
            if entry.running {
                entry.queued = Some(entry.queued.map_or(scene, |queued| merged(queued, scene)));
                return;
            }
            entry.running = true;
        }
        let mut guard = self.favorites_run_guard(account);
        runtime.spawn(async move {
            let (core, account) = (guard.core.clone(), guard.account.clone());
            let mut next = Some(scene);
            while let Some(scene) = next {
                let result = core
                    .session_request(&account, "favorites", |fence| {
                        core.sync_favorites(&account, fence, scene)
                    })
                    .await;
                let again = matches!(&result, Ok(report) if report.wants_another_run());
                if let Ok(report) = &result {
                    if !report.detail_applied_ids.is_empty() {
                        let applied_ids = report.detail_applied_ids.clone();
                        let core = core.clone();
                        let owned = account.clone();
                        if let Ok(guard) = core.lock_account(&owned).await {
                            let _ = blocking(move || {
                                let _guard = guard;
                                core.prefetch_favorite_note_bodies(&owned, &applied_ids);
                                Ok(())
                            })
                            .await;
                        }
                    }
                }
                core.report_favorites(&account, scene, result);
                next = core.next_favorites_run(&account, again.then_some(scene));
            }
            // next_favorites_run cleared the run state.
            guard.disarm();
        });
    }

    pub(super) fn favorites_run_guard(self: &Arc<Self>, account: &str) -> FavoritesRunGuard {
        FavoritesRunGuard {
            core: self.clone(),
            account: account.to_owned(),
            armed: true,
        }
    }

    /// The next run of `account`: the one asked for during the last run,
    /// merged with `again` when the last run should continue.
    pub(super) fn next_favorites_run(
        &self,
        account: &str,
        again: Option<FavoriteSyncScene>,
    ) -> Option<FavoriteSyncScene> {
        let mut memory = self
            .favorite_runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = memory.accounts.get_mut(account)?;
        let next = match (again, entry.queued.take()) {
            (Some(again), Some(queued)) => Some(merged(again, queued)),
            (again, queued) => again.or(queued),
        };
        entry.running = next.is_some();
        next
    }

    /// Forget what is remembered in memory for `account`.
    pub(crate) fn forget_favorites(&self, account: &str) {
        if let Ok(mut memory) = self.favorite_runs.lock() {
            if let Some(entry) = memory.accounts.get_mut(account) {
                entry.usage = None;
                entry.security_check = false;
            }
        }
    }

    pub(super) fn favorites_usage(&self, account: &str) -> Option<FavoriteUsage> {
        self.favorite_runs
            .lock()
            .ok()?
            .accounts
            .get(account)
            .and_then(|entry| entry.usage)
    }

    pub(super) fn update_favorites_memory(
        &self,
        account: &str,
        update: impl FnOnce(&mut AccountFavorites),
    ) {
        if let Ok(mut memory) = self.favorite_runs.lock() {
            update(memory.accounts.entry(account.to_owned()).or_default());
        }
    }

    pub(super) fn favorites_security_check(&self, account: &str) -> bool {
        self.favorite_runs.lock().is_ok_and(|memory| {
            memory
                .accounts
                .get(account)
                .is_some_and(|entry| entry.security_check)
        })
    }

    fn report_favorites(
        &self,
        account: &str,
        scene: FavoriteSyncScene,
        result: Result<FavoritesReport>,
    ) {
        let data = match result {
            Ok(report) => crate::FavoritesSyncEvent::Complete { report, scene },
            Err(error) => crate::FavoritesSyncEvent::Failed {
                error_code: wechat_error::ErrorCode::of(&error)
                    .map(wechat_error::ErrorCode::as_str),
                scene,
            },
        };
        let _ = self.store.append_event(account, &data);
    }
}
