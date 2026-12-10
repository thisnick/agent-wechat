//! Unregister profiles without deleting their official files or operational receipts.
use super::*;
use wechat_error::codes;

impl Store {
    pub fn remove_account(&self, account: &str) -> Result<()> {
        // All account sidecar writes also hold this lock and recheck registration.
        let mut registry = self.registry()?;
        registry.require_registered(account)?;
        let path = self.account_dir(account)?.join("agent/control.sqlite");
        if !fs::symlink_metadata(&path)?.is_file() || !wechat_platform::private_path(&path)? {
            bail!("invalid account sidecar permissions");
        }
        let mut admitted = self
            .admitted
            .lock()
            .map_err(|_| anyhow::anyhow!("database admission lock poisoned"))?;
        let mut controls = self
            .controls
            .lock()
            .map_err(|_| anyhow::anyhow!("control connection cache lock poisoned"))?;
        if let Some(cached) = controls.remove(&path) {
            Self::close_cached_control(&path, cached, &mut admitted)?;
        }
        let (handles, active) = self.pinned_handles(&path);
        let counted = self.counted(Database::Control).for_path(&path);
        let (control, ()) = admission::open_prepared(
            &path,
            &counted,
            Some(&admitted),
            Some((&handles, active)),
            operations::ACCOUNT_SCHEMA_VERSION,
            Self::prepare_account,
        )?;
        let held = HeldControl {
            db: control,
            handles,
        };
        let check_result: Result<()> = (|| {
            let signed_in: bool = held.db.query_row("SELECT EXISTS(SELECT 1 FROM runtime WHERE key='account-state') AND NOT EXISTS(SELECT 1 FROM runtime WHERE key='logged-out')", [], |r| r.get(0))?;
            if signed_in {
                bail!(codes::ACCOUNT_SIGN_OUT_REQUIRED);
            }
            let pending: bool = held.db.query_row("SELECT EXISTS(SELECT 1 FROM operations WHERE state NOT IN ('succeeded','failed','cancelled','rejected','expired','needs_login','needs_review')) OR EXISTS(SELECT 1 FROM runtime WHERE key='logout-pending') OR EXISTS(SELECT 1 FROM media_jobs WHERE state IN ('queued','running')) OR EXISTS(SELECT 1 FROM outbox WHERE state IN ('queued','submitting')) OR EXISTS(SELECT 1 FROM call_sessions WHERE state!='ended')", [], |r| r.get(0))?;
            if pending {
                bail!(codes::OPERATION_IN_PROGRESS);
            }
            Ok(())
        })();
        let close_result = match &check_result {
            Err(error) if Self::is_fatal_control_error(error) => {
                held.close_without_checkpoint();
                Ok(())
            }
            _ => held.close(),
        };
        if wechat_platform::use_current_user_default_owner().is_err() {
            let _ = admission::reclaim_companions(&path);
        }
        check_result?;
        close_result?;
        admitted.remove(&path);
        Self::unregister(&mut registry, account)
    }

    /// Marks `account` removed in the registry, whose lock the caller holds,
    /// and drops it from the registry's copy of the active accounts once the
    /// change is committed.
    pub(crate) fn unregister(
        registry: &mut registry::RegistryGuard<'_>,
        account: &str,
    ) -> Result<()> {
        let tx = registry.transaction()?;
        // Retain profile paths, key references and IDs for recovery and prevent reuse
        // by an old account-scoped token. Only its display alias becomes available.
        tx.execute(
            "UPDATE accounts SET removed_at=?2 WHERE id=?1 AND removed_at IS NULL",
            params![account, operations::unix_seconds()],
        )?;
        tx.execute(
            "UPDATE account_settings SET alias=NULL WHERE account_id=?1",
            [account],
        )?;
        let committed = tx.commit();
        registry.after_commit(committed, |active| {
            active.remove(account);
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unresolved_call_prevents_unregistering_its_recovery_records() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        store.begin_call("a", "call", "generation").unwrap();
        store.put_runtime("a", "logged-out", b"1").unwrap();
        assert_eq!(
            store.remove_account("a").unwrap_err().to_string(),
            "operation_in_progress"
        );
        store.finish_call("a", "call", false).unwrap();
        assert!(store.remove_account("a").is_err());
        store.finish_call("a", "call", true).unwrap();
        store.remove_account("a").unwrap();
    }
    #[test]
    fn removal_preserves_files_reserves_identity_and_survives_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let store = Store::open(&root).unwrap();
        let account = store
            .create_account_with_alias("one", Some("Personal"))
            .unwrap();
        store.create_account("two").unwrap();
        let unknown = account.profile_path.join("unknown-file");
        fs::write(&unknown, b"retain these bytes").unwrap();
        store
            .put_runtime("one", "account-state", b"saved credentials")
            .unwrap();
        assert_eq!(
            store.remove_account("one").unwrap_err().to_string(),
            "account_sign_out_required"
        );
        store.put_runtime("one", "logged-out", b"1").unwrap();
        store.remove_account("one").unwrap();
        assert!(store.account("one").is_err());
        assert!(store.resolve_account("Personal").is_err());
        assert!(store.put_runtime("one", "desired", b"connected").is_err());
        assert_eq!(fs::read(&unknown).unwrap(), b"retain these bytes");
        assert!(root.join("accounts/one/agent/control.sqlite").is_file());
        assert!(store.create_account("one").is_err());
        store.set_account_alias("two", "Personal").unwrap();
        drop(store);
        let store = Store::open_existing(&root).unwrap();
        assert_eq!(store.accounts().unwrap().len(), 1);
        assert_eq!(store.resolve_account("Personal").unwrap(), "two");
        assert_eq!(fs::read(&unknown).unwrap(), b"retain these bytes");
    }
    #[test]
    fn removing_a_direct_profile_keeps_external_files_and_key_reference() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("official-profile");
        private_dir(&source).unwrap();
        fs::write(source.join("unknown.official"), b"official bytes").unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.attach("direct", &source, true).unwrap();
        let keys = temp.path().join("keys.json");
        wechat_platform::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&keys)
            .unwrap();
        store.set_keys_file("direct", &keys).unwrap();
        store.remove_account("direct").unwrap();
        assert_eq!(
            fs::read(source.join("unknown.official")).unwrap(),
            b"official bytes"
        );
        assert!(keys.is_file());
        assert!(store.set_account_alias("direct", "renamed").is_err());
        assert!(store.set_keys_file("direct", &keys).is_err());
        let registry = store.registry().unwrap();
        let retained: String = registry
            .query_row(
                "SELECT keys_file FROM account_settings WHERE account_id='direct'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(PathBuf::from(retained), fs::canonicalize(keys).unwrap());
    }
    #[test]
    fn pending_operations_block_removal() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        store
            .control("one", |db| {
                db.execute(
                    "INSERT INTO operations VALUES('pending','login','awaiting_scan','{}','0','0')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store.remove_account("one").unwrap_err().to_string(),
            "operation_in_progress"
        );
        assert!(store.account("one").is_ok());
        store
            .control("one", |db| {
                db.execute("UPDATE operations SET state='cancelled'", [])?;
                Ok(())
            })
            .unwrap();
        store.remove_account("one").unwrap();
    }
    #[test]
    fn a_call_waiting_on_a_removal_finds_the_account_gone() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        store.put_runtime("one", "value", b"before").unwrap();
        // Hold the registry lock as `remove_account` does from its pending-work
        // check to its commit, and start a sidecar call meanwhile. Whether the
        // call waits for the lock or starts after it is released, it must see
        // the removal: the commit and the copy of the active accounts change
        // before the lock is released.
        let mut registry = store.registry().unwrap();
        let waiting = std::thread::spawn({
            let store = store.clone();
            move || store.runtime("one", "value")
        });
        Store::unregister(&mut registry, "one").unwrap();
        drop(registry);
        let error = waiting.join().unwrap().unwrap_err();
        assert_eq!(error.to_string(), "account not found");
        let error = store.put_runtime("one", "value", b"after").unwrap_err();
        assert_eq!(error.to_string(), "account not found");
        assert_eq!(
            store.account("one").unwrap_err().to_string(),
            "account not found"
        );
    }
    #[test]
    fn an_account_is_found_by_id_until_it_is_removed() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        let missing = store.account("one").unwrap_err();
        assert_eq!(missing.to_string(), "account not found");
        let created = store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        // A new account is usable on the very next call.
        let found = store.account("one").unwrap();
        assert_eq!(found.id, "one");
        assert_eq!(found.profile_path, created.profile_path);
        assert_eq!(found.storage_mode, "managed");
        store.put_runtime("one", "value", b"new").unwrap();
        store.remove_account("one").unwrap();
        assert_eq!(
            store.account("one").unwrap_err().to_string(),
            "account not found"
        );
        assert_eq!(store.account("two").unwrap().id, "two");
        // An ID no account may have is not found either, as before.
        let invalid = store.account("../one").unwrap_err();
        assert_eq!(invalid.to_string(), "account not found");
    }
    #[test]
    fn a_closed_store_says_so_before_looking_up_the_account() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        store.put_runtime("one", "value", b"kept").unwrap();
        store.close().unwrap();
        for error in [
            store.account("one").unwrap_err(),
            store.account("missing").unwrap_err(),
            store.runtime("one", "value").unwrap_err(),
            store.runtime("missing", "value").unwrap_err(),
            store.accounts().unwrap_err(),
            store.keys_file("one").unwrap_err(),
            store.account_settings("one").unwrap_err(),
        ] {
            assert_eq!(error.to_string(), "store is closed");
        }
    }
}
