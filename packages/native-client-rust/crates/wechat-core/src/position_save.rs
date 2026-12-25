//! Saves of the account's sync positions to the official profile: how a
//! journaled save is staged, what it is counted as, and what a failed one does
//! to the pass it is part of.
use super::*;
use std::panic::Location;
use wechat_profile::{AccountPosition, MmkvPublication, ProfileError, StagedMmkv};

/// The store files a save starts from and the position it saves, as its
/// journal keeps them.
pub(super) struct PositionSave<'a> {
    pub(super) position: AccountPosition,
    pub(super) username: &'a str,
    pub(super) data: &'a [u8],
    pub(super) metadata: &'a [u8],
    pub(super) value: &'a [u8],
}

impl PositionSave<'_> {
    /// Whether a new save should rewrite the store. Its journal keeps the
    /// answer, so that a repeated save stages the same files.
    pub(super) fn needs_rewrite(&self) -> Result<bool> {
        Ok(wechat_profile::account_position_needs_rewrite(
            self.data,
            self.metadata,
            self.username,
            self.position,
            self.value,
        )?)
    }

    /// Stage the save, from nothing but its journal. An append that no longer
    /// fits becomes a rewrite: journals written before rewrites existed can
    /// only ask for an append, and may be waiting on a full store.
    pub(super) fn stage(&self, rewrite: bool) -> Result<StagedMmkv> {
        let stage = |rewrite: bool| {
            let stage = if rewrite {
                wechat_profile::stage_account_position_rewrite
            } else {
                wechat_profile::stage_account_position
            };
            stage(
                self.data,
                self.metadata,
                self.username,
                self.position,
                self.value,
            )
        };
        Ok(match stage(rewrite) {
            Err(ProfileError::ResourceLimit) if !rewrite => stage(true),
            staged => staged,
        }?)
    }
}

/// What each account's background work last failed with, and when that was
/// logged: a failure that repeats on every pass is logged once in a while.
pub(super) type LoggedFailures = Mutex<BTreeMap<(String, &'static str), (String, Instant)>>;

/// What a failed save is logged as.
pub(super) const UNSAVED: &str = "sync position not saved";

const LOG_AGAIN: Duration = Duration::from_secs(600);

/// The position's store, or a save waiting for it, belongs to another account.
fn wrong_account(error: &anyhow::Error) -> bool {
    let mismatch = [
        codes::CONTACT_PUBLICATION_IDENTITY_OR_GENERATION_MISMATCH,
        codes::ACCOUNT_IDENTITY_MISMATCH,
        codes::ACCOUNT_DEVICE_MISMATCH,
    ];
    mismatch.iter().any(|code| code.is_in(error))
        || matches!(error.downcast_ref(), Some(ProfileError::AccountMismatch))
}

impl Core {
    /// Count a finished save by its store and the code that made it.
    #[track_caller]
    pub(super) fn count_position_save(
        &self,
        position: AccountPosition,
        staged: &StagedMmkv,
        published: &MmkvPublication,
        journal: usize,
    ) {
        let label = crate::PositionSaveLabel {
            store: position.store().trim_start_matches("config/"),
            caller: Location::caller(),
        };
        let mut written = 0;
        if published.data_replaced {
            written += staged.data().len();
        }
        if published.metadata_replaced {
            written += staged.metadata().len() * if staged.is_rewrite() { 2 } else { 1 };
        }
        let counts = &self.loop_counts.positions;
        counts.saves.record(label);
        counts.written_bytes.add(label, written as u64);
        counts.file_bytes.add(label, staged.data().len() as u64);
        counts.journal_bytes.add(label, journal as u64);
    }

    /// Publish a staged save to `rs_config`, as long as `guard` holds.
    pub(super) fn publish_contact_position(
        &self,
        account: &str,
        path: &std::path::Path,
        staged: &StagedMmkv,
        purpose: &str,
        guard: contact_sync::ContactCheckpointGuard<'_>,
    ) -> Result<MmkvPublication> {
        use contact_sync::ContactCheckpointGuard as Guard;
        let options = self.write_options(account, purpose)?;
        let allowed = || match guard {
            Guard::Push(fence) => self.push_state(account, fence).is_ok(),
            Guard::Session(fence) => {
                let logged_out = self.store.runtime(account, "logged-out");
                matches!(logged_out, Ok(None)) && self.session_state(account, fence).is_ok()
            }
            Guard::Offline => true,
        };
        Ok(wechat_profile::publish_mmkv_append_guarded(
            path, staged, &options, allowed,
        )?)
    }

    /// The end of a contact or WeCom position save within a contact sync. A
    /// failed save stays pending for the next sync. It doesn't stop this one,
    /// which at sign-in would keep push from becoming ready, unless the session
    /// ended or the profile belongs to another account.
    pub(super) fn contact_position_saved(
        &self,
        account: &str,
        fence: &SessionFence,
        saved: Result<()>,
    ) -> Result<()> {
        if let Err(error) = saved {
            self.push_state(account, fence)?;
            if wrong_account(&error) {
                return Err(error);
            }
            self.count_sync(crate::SyncWork::ProfileCheckpointFailed);
            self.log_failure(account, UNSAVED, &error);
        }
        Ok(())
    }

    /// Finish the local profile updates that are still pending, without a
    /// connection. For a signed-out account that is only a rewrite of a
    /// position store that stopped halfway.
    pub fn recover_projection(&self, account: &str) -> Result<Value> {
        let (finished, failed) = self.finish_stopped_rewrites(account);
        let mut recovered = match self.account_state(account) {
            Ok(_) => {
                let guard = contact_sync::ContactCheckpointGuard::Offline;
                self.finish_projection_recovery(account, guard, None)?
            }
            Err(error) if codes::AUTH_REQUIRED.is(&error) && finished.len() + failed.len() > 0 => {
                json!({
                    "signedOut": true,
                    "projectedCommands": 0,
                    "projectedSends": 0,
                    "pendingCommands": 0,
                    "pendingBatches": self.store.pending_sync_count(account)?,
                    "heldBatches": [],
                })
            }
            Err(error) => return Err(error),
        };
        recovered["finishedRewrites"] = json!(finished);
        recovered["failedPositionSaves"] = json!(failed);
        Ok(recovered)
    }

    /// Finish the files of each rewrite that stopped between its data file and
    /// its final metadata. Returns the stores that were finished, and those
    /// that couldn't be: a store that fails doesn't hold back the others.
    fn finish_stopped_rewrites(&self, account: &str) -> (Vec<&'static str>, Vec<Value>) {
        let (mut finished, mut failed) = (Vec::new(), Vec::new());
        for (purpose, position) in [
            ("cursor-publication", AccountPosition::Messages),
            ("contact-cursor-publication", AccountPosition::Contacts),
            ("openim-cursor-publication", AccountPosition::WeCom),
        ] {
            let file = position.store();
            match self.finish_stopped_rewrite(account, purpose, position) {
                Ok(false) => {}
                Ok(true) => finished.push(file),
                Err(error) => {
                    self.log_failure(account, UNSAVED, &error);
                    failed.push(json!({"file": file, "error": format!("{error:#}")}));
                }
            }
        }
        (finished, failed)
    }

    /// Finish one stopped rewrite from its journal, if there is one.
    /// Everything before a journaled position was applied when the save
    /// started, so this needs neither a session nor an empty queue. The
    /// journal stays for the next regular save, which retires it.
    fn finish_stopped_rewrite(
        &self,
        account: &str,
        purpose: &str,
        position: AccountPosition,
    ) -> Result<bool> {
        let Some(sealed) = self.store.runtime(account, purpose)? else {
            return Ok(false);
        };
        if self.identity_binding(account)?.is_none() {
            return Ok(false);
        }
        let identity = self.profile_identity(account)?;
        let (location, _) = self.profile_location_keys(account)?;
        let path = match position {
            AccountPosition::Messages => wechat_profile::account_sync_store_path,
            _ => wechat_profile::account_contact_sync_store_path,
        }(&location, &identity)?;
        let read =
            |path: &std::path::Path, max| checkpoint::read_cursor_file(path, location.root(), max);
        let data = read(&path, 4 * 1024 * 1024)?;
        let metadata = read(&path.with_extension("crc"), 4096)?;
        if !wechat_profile::mmkv_rewrite_unfinished(&data, &metadata) {
            return Ok(false);
        }
        // The message journal has the same fields.
        let journal: contact_sync::Publication =
            serde_json::from_slice(&self.vault.open_record(account, purpose, &sealed)?)?;
        if journal.username != identity.username {
            bail!(codes::ACCOUNT_IDENTITY_MISMATCH);
        }
        let staged = journal.save(position).stage(journal.rewrite)?;
        let options = self.repair_options(account, purpose)?;
        wechat_profile::publish_mmkv_append(&path, &staged, &options)?;
        Ok(true)
    }

    /// Save the received message position to the official profile, as part of a
    /// pass with more work to do. A save that fails stays pending for the next
    /// pass. It says nothing about the connection, so it doesn't end the pass.
    pub(crate) fn save_profile_checkpoint(&self, account: &str) {
        if let Err(error) = self.publish_profile_checkpoint(account) {
            self.count_sync(crate::SyncWork::ProfileCheckpointFailed);
            self.log_failure(account, UNSAVED, &error);
        }
    }

    /// Log that `what` failed for the account, unless the same failure was
    /// logged a short while ago. The text starts with the error's code if it
    /// has one.
    pub(super) fn log_failure(&self, account: &str, what: &'static str, error: &anyhow::Error) {
        let reason = format!("{error:#}");
        let Ok(mut logged) = self.logged_failures.lock() else {
            return;
        };
        let key = (account.to_owned(), what);
        let repeated = logged
            .get(&key)
            .is_some_and(|(last, at)| *last == reason && at.elapsed() < LOG_AGAIN);
        if !repeated {
            eprintln!("[wechat-worker] {what}: {reason}");
            logged.insert(key, (reason, Instant::now()));
        }
    }
}
