//! Bounded, TTL-evicted in-memory registry for ephemeral download bundles.
use super::{plan::DownloadPlan, types::*};
use crate::Core;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, MutexGuard,
    },
    time::{Duration, Instant},
};

pub(crate) const MAX_BUNDLES_PER_ACCOUNT: usize = 32;
pub(crate) const BUNDLE_IDLE_TTL: Duration = Duration::from_secs(30 * 60);

/// Ephemeral in-memory registry of active and recently prepared message downloads.
#[derive(Default)]
pub(crate) struct DownloadRegistry {
    bundles: BTreeMap<(String, String), BundleRecord>,
}

/// Session fence invalidating ephemeral bundles on sign-out or ownership-generation changes,
/// while surviving ordinary in-session key renewals (`renew_session`).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DownloadFence {
    pub logout_epoch: Option<Vec<u8>>,
    pub logged_out: bool,
    pub validated_generation: Option<Vec<u8>>,
}

pub(crate) struct BundleRecord {
    pub plan: DownloadPlan,
    pub fence: DownloadFence,
    pub public: MessageDownload,
    pub finalized: Option<FinalizedBundle>,
    pub cancel: Arc<AtomicBool>,
    pub owned_jobs: Vec<String>,
    pub last_touched: Instant,
}

#[derive(Clone)]
pub(crate) struct FinalizedBundle {
    pub packaging: DownloadPackaging,
    pub filename: String,
    pub content_type: String,
    pub content_bytes: u64,
    pub entries: Vec<FinalizedEntry>,
}

#[derive(Clone)]
pub(crate) enum FinalizedEntry {
    Memory {
        name: String,
        mtime: (u16, u16),
        bytes: Vec<u8>,
    },
    Asset {
        name: String,
        mtime: (u16, u16),
        asset_id: String,
        use_preview: bool,
        byte_length: u64,
        crc32: u32,
    },
}

#[derive(Clone)]
pub(crate) struct RuntimeItem {
    pub candidate_idx: usize,
    pub item: MessageDownloadItem,
    pub active_job: Option<String>,
    pub use_preview: bool,
    pub verified_sha256: Option<String>,
    pub verified_crc32: Option<u32>,
    pub verified_mime: Option<String>,
    pub settled: bool,
}

impl DownloadRegistry {
    pub(crate) fn sweep(&mut self, account: &str, now: Instant) {
        self.bundles.retain(|(acc, _), rec| {
            if acc != account {
                return true;
            }
            rec.public.state == DownloadBundleState::Preparing
                || now.saturating_duration_since(rec.last_touched) < BUNDLE_IDLE_TTL
        });
        while self.account_count(account) >= MAX_BUNDLES_PER_ACCOUNT {
            let victim = self
                .bundles
                .iter()
                .filter(|((acc, _), _)| acc == account)
                .min_by_key(|(_, rec)| {
                    (
                        rec.public.state == DownloadBundleState::Preparing,
                        rec.last_touched,
                    )
                })
                .map(|(k, _)| k.clone());
            let Some(key) = victim else {
                break;
            };
            if let Some(rec) = self.bundles.remove(&key) {
                rec.cancel.store(true, Ordering::Release);
            }
        }
    }

    fn account_count(&self, account: &str) -> usize {
        self.bundles
            .keys()
            .filter(|(acc, _)| acc == account)
            .count()
    }

    pub(crate) fn insert(&mut self, account: &str, id: &str, record: BundleRecord) {
        self.sweep(account, Instant::now());
        self.bundles
            .insert((account.to_owned(), id.to_owned()), record);
    }

    pub(crate) fn get_mut(&mut self, account: &str, id: &str) -> Option<&mut BundleRecord> {
        let now = Instant::now();
        let key = (account.to_owned(), id.to_owned());
        if let Some(rec) = self.bundles.get(&key) {
            if rec.public.state != DownloadBundleState::Preparing
                && now.saturating_duration_since(rec.last_touched) >= BUNDLE_IDLE_TTL
            {
                self.bundles.remove(&key);
                return None;
            }
        }
        let rec = self.bundles.get_mut(&key)?;
        rec.last_touched = now;
        Some(rec)
    }

    pub(crate) fn remove(&mut self, account: &str, id: &str) -> Option<BundleRecord> {
        self.bundles.remove(&(account.to_owned(), id.to_owned()))
    }

    pub(crate) fn clear_account(&mut self, account: &str) {
        let keys: Vec<(String, String)> = self
            .bundles
            .keys()
            .filter(|(acc, _)| acc == account)
            .cloned()
            .collect();
        for key in keys {
            if let Some(rec) = self.bundles.remove(&key) {
                rec.cancel.store(true, Ordering::Release);
            }
        }
    }
}

pub(crate) fn lock_registry(
    core: &Core,
) -> std::result::Result<MutexGuard<'_, DownloadRegistry>, DownloadError> {
    core.message_downloads
        .lock()
        .map_err(|_| DownloadError::Internal("download_registry_unavailable".into()))
}

pub(crate) fn current_download_fence(
    core: &Core,
    account: &str,
) -> std::result::Result<DownloadFence, DownloadError> {
    core.store
        .account(account)
        .map_err(|_| DownloadError::AccountNotFound)?;
    let logout_epoch = core
        .store
        .runtime(account, "logout-epoch")
        .map_err(|e| DownloadError::Internal(e.to_string()))?;
    let logged_out = core
        .store
        .runtime(account, "logged-out")
        .map_err(|e| DownloadError::Internal(e.to_string()))?
        .is_some();
    let validated_generation = core
        .store
        .runtime(account, "validated-generation")
        .map_err(|e| DownloadError::Internal(e.to_string()))?;
    Ok(DownloadFence {
        logout_epoch,
        logged_out,
        validated_generation,
    })
}
