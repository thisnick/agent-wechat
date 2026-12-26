//! Request-owned read connections. These never migrate a schema or create a store.
use crate::*;
use rusqlite::OpenFlags;

fn pin(path: &Path, counted: &store_counts::Counted) -> Result<Connection> {
    let metadata = fs::symlink_metadata(path)?;
    anyhow::ensure!(
        metadata.is_file() && wechat_platform::private_path(path)?,
        "invalid read snapshot path"
    );
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    counted.for_path(path).attach(&db);
    db.busy_timeout(std::time::Duration::from_secs(2))?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; BEGIN;")?;
    // BEGIN alone does not establish a WAL snapshot.
    db.query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
        r.get::<_, i64>(0)
    })?;
    Ok(db)
}

impl Store {
    /// Caller coordinates this admission with profile writes. Registry and account
    /// read transactions survive until this request-owned Store is dropped.
    #[track_caller]
    pub fn read_snapshot(self: &Arc<Self>, account: &str) -> Result<Self> {
        let _scope = store_counts::scope(Location::caller());
        let default_owner_ok = wechat_platform::use_current_user_default_owner().is_ok();
        // Only our admitted operational stores change journal mode. Official
        // profile modes are never changed by the reader.
        let registry_path = self.root.join("registry.sqlite");
        {
            let registry = self.registry()?;
            let mode: String = registry.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
            if !mode.eq_ignore_ascii_case("wal") {
                registry.pragma_update(None, "journal_mode", "WAL")?;
            }
            registry.query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
                r.get::<_, i64>(0)
            })?;
        }
        let (control, db) = self.control(account, |db| {
            let mode: String = db.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
            if !mode.eq_ignore_ascii_case("wal") {
                db.pragma_update(None, "journal_mode", "WAL")?;
            }
            // Establish a WAL read transaction on the cached connection before
            // opening the read-only snapshot so `-shm` stays mapped by the
            // persistent connection across snapshot teardown.
            db.query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
                r.get::<_, i64>(0)
            })?;
            let control_path = self.account_dir(account)?.join("agent/control.sqlite");
            let counted = self
                .counted(Database::Control)
                .for_path(&control_path)
                .for_snapshot();
            let (handles, _) = self.pinned_handles(&control_path);
            let pinned_control = HeldControl {
                db: pin(&control_path, &counted)?,
                handles,
            };
            if !default_owner_ok {
                let _ = crate::admission::reclaim_companions(&control_path);
            }
            // Pin registry while still holding `self.db` so a concurrent
            // `Store::close()` cannot close `registry.sqlite` and latch the
            // store closed before this read-only handle opens.
            let counted = self
                .counted(Database::Registry)
                .for_path(&registry_path)
                .for_snapshot();
            let pinned_registry = pin(&registry_path, &counted)?;
            if !default_owner_ok {
                let _ = crate::admission::reclaim_companions(&registry_path);
            }
            crate::registry::require_registered_in(&pinned_registry, account)?;
            Ok((pinned_control, pinned_registry))
        })?;
        Ok(Self {
            root: self.root.clone(),
            server_id: self.server_id.clone(),
            // No copy of the active accounts: lookups read the pinned registry.
            db: Mutex::new(Some(registry::Registry::pinned(db))),
            admitted: Mutex::new(Default::default()),
            controls: Mutex::new(Default::default()),
            active_handles: self.active_handles.clone(),
            _lease: self._lease.clone(),
            snapshot: Some((account.into(), Mutex::new(Some(control)))),
            counters: self.counters.clone(),
            allow_unsafe_protocol: self.allow_unsafe_protocol.clone(),
        })
    }

    pub fn is_read_snapshot(&self) -> bool {
        self.snapshot.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readers_retain_their_boundary_without_blocking_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        store.put_runtime("one", "value", b"old").unwrap();
        let a = store.read_snapshot("one").unwrap();
        let b = store.read_snapshot("one").unwrap();
        store.put_runtime("one", "value", b"new").unwrap();
        store
            .append_event(
                "one",
                &Diagnostic::new(EventKind::AccountPush, serde_json::json!({})),
            )
            .unwrap();
        assert_eq!(
            a.runtime("one", "value").unwrap().as_deref(),
            Some(b"old".as_slice())
        );
        assert_eq!(b.event_boundary("one").unwrap(), "0");
        assert!(a.put_runtime("one", "value", b"bad").is_err());
        assert!(a.runtime("other", "value").is_err());
        assert!(a.storage_usage("one").unwrap().file_bytes > 0);
        assert_eq!(store.event_boundary("one").unwrap(), "1");
    }
    #[test]
    fn readers_look_up_accounts_in_their_pinned_registry() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        store.put_runtime("one", "value", b"old").unwrap();
        let reader = store.read_snapshot("one").unwrap();
        store.create_account("two").unwrap();
        // Unregister it as `remove_account` does, leaving its files alone.
        Store::unregister(&mut store.registry().unwrap(), "one").unwrap();
        assert!(store.account("one").is_err());
        // The reader still sees the registry as it was when it was taken.
        assert_eq!(reader.account("one").unwrap().id, "one");
        let missing = reader.account("two").unwrap_err();
        assert_eq!(missing.to_string(), "account not found");
        assert_eq!(
            reader.runtime("one", "value").unwrap().as_deref(),
            Some(b"old".as_slice())
        );
    }
}
