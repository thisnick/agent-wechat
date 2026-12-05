use super::*;
use crate::{private_dir, AccountSettings, Database};
use std::{fs, sync::Arc};

/// Statements `work` runs on `registry.sqlite`, read snapshots included.
fn registry_statements(store: &Store, work: impl FnOnce()) -> u64 {
    let before = store.counts();
    work();
    let counted = store.counts().since(&before);
    let statements = counted.statements.iter();
    let registry = statements.filter(|(label, _)| label.database == Database::Registry);
    registry.map(|(_, count)| count).sum()
}

/// The copy of the active accounts equals what the database holds.
#[track_caller]
fn assert_copy_matches_database(store: &Store) {
    let copied = format!("{:?}", store.accounts().unwrap());
    let stored = select_active(&store.registry().unwrap()).unwrap();
    assert_eq!(copied, format!("{stored:?}"));
}

/// Makes the registry refuse the next commit of a transaction that runs
/// `event` on `accounts`, as a failed write to disk would: a temporary
/// trigger leaves a deferred foreign key unmet, so SQLite refuses the
/// `COMMIT` and the transaction is rolled back.
fn refuse_commits_after(store: &Store, event: &str) {
    let sql = format!(
        "CREATE TEMP TABLE IF NOT EXISTS parent(id TEXT PRIMARY KEY);
         CREATE TEMP TABLE IF NOT EXISTS child(
             parent TEXT REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TEMP TRIGGER refuse AFTER {event} ON accounts
         BEGIN INSERT INTO child VALUES('missing'); END;"
    );
    store.registry().unwrap().execute_batch(&sql).unwrap();
}

fn allow_commits(store: &Store) {
    let sql = "DROP TRIGGER temp.refuse";
    store.registry().unwrap().execute_batch(sql).unwrap();
}

#[test]
fn a_registered_account_is_checked_without_reading_the_registry() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    store.put_runtime("one", "value", b"kept").unwrap();
    let statements = registry_statements(&store, || {
        assert_eq!(store.account("one").unwrap().id, "one");
        assert_eq!(store.accounts().unwrap().len(), 1);
        assert!(store.runtime("one", "value").unwrap().is_some());
        let missing = store.account("two").unwrap_err();
        assert_eq!(missing.to_string(), "account not found");
        let missing = store.runtime("two", "value").unwrap_err();
        assert_eq!(missing.to_string(), "account not found");
    });
    assert_eq!(statements, 0);
    // The key file is not copied: one query, with no separate lookup of
    // the account first.
    let statements = registry_statements(&store, || {
        assert!(store.keys_file("one").unwrap().is_none());
    });
    assert_eq!(statements, 1);
    // A read snapshot keeps no copy and asks its pinned registry.
    let reader = store.read_snapshot("one").unwrap();
    let statements = registry_statements(&store, || {
        assert_eq!(reader.account("one").unwrap().id, "one");
    });
    assert_eq!(statements, 1);
}

#[test]
fn the_copy_follows_registrations_and_removals() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("data");
    let store = Store::open(&root).unwrap();
    assert_copy_matches_database(&store);
    store.create_account("managed").unwrap();
    let source = temp.path().join("official-profile");
    private_dir(&source).unwrap();
    store.attach("direct", &source, true).unwrap();
    assert_copy_matches_database(&store);
    store.remove_account("managed").unwrap();
    assert_copy_matches_database(&store);
    // A removed ID can't be registered again, so the copy never gains it.
    assert!(store.create_account("managed").is_err());
    let accounts = store.accounts().unwrap();
    let ids: Vec<_> = accounts.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["direct"]);
    assert_copy_matches_database(&store);
    // A store opened again reads the same accounts.
    let before = format!("{accounts:?}");
    drop(store);
    let store = Store::open_existing(&root).unwrap();
    assert_eq!(format!("{:?}", store.accounts().unwrap()), before);
}

#[test]
fn a_registration_whose_commit_fails_is_not_copied() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("data")).unwrap();
    store.create_account("one").unwrap();
    refuse_commits_after(&store, "INSERT");
    let error = store.create_account("two").unwrap_err();
    let failed = "profile published but registry commit failed; \
         preserve the account directory for recovery";
    assert_eq!(error.to_string(), failed);
    // The copy was set aside: the next lookup reads the database again,
    // and the one after it doesn't.
    let statements = registry_statements(&store, || {
        let missing = store.account("two").unwrap_err();
        assert_eq!(missing.to_string(), "account not found");
    });
    assert_eq!(statements, 1);
    let statements = registry_statements(&store, || {
        assert!(store.runtime("two", "value").is_err());
        store.put_runtime("one", "value", b"still usable").unwrap();
    });
    assert_eq!(statements, 0);
    assert_copy_matches_database(&store);
    allow_commits(&store);
    // As before, the published directory is kept for recovery.
    assert!(store.create_account("two").is_err());
    store.create_account("three").unwrap();
    assert_copy_matches_database(&store);
}

#[test]
fn a_removal_whose_commit_fails_leaves_the_account_usable() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("data")).unwrap();
    store.create_account("one").unwrap();
    refuse_commits_after(&store, "UPDATE");
    let error = store.remove_account("one").unwrap_err();
    assert!(error.to_string().contains("FOREIGN KEY"), "{error}");
    let statements = registry_statements(&store, || {
        assert_eq!(store.account("one").unwrap().id, "one");
    });
    assert_eq!(statements, 1);
    store.put_runtime("one", "value", b"still usable").unwrap();
    assert_copy_matches_database(&store);
    allow_commits(&store);
    store.remove_account("one").unwrap();
    let missing = store.account("one").unwrap_err();
    assert_eq!(missing.to_string(), "account not found");
    assert_copy_matches_database(&store);
}

#[test]
fn settings_outside_the_copy_show_on_the_next_call() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("data")).unwrap();
    let created = store.create_account("one").unwrap();
    store.set_account_alias("one", "personal").unwrap();
    let settings = AccountSettings {
        auto_download_max_bytes: 0,
    };
    store.set_account_settings("one", &settings).unwrap();
    let keys = temp.path().join("keys.json");
    wechat_platform::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&keys)
        .unwrap();
    store.set_keys_file("one", &keys).unwrap();
    let alias = store.account_alias("one").unwrap();
    assert_eq!(alias.as_deref(), Some("personal"));
    assert_eq!(store.resolve_account("personal").unwrap(), "one");
    let settings = store.account_settings("one").unwrap();
    assert_eq!(settings.auto_download_max_bytes, 0);
    let keys = fs::canonicalize(&keys).unwrap();
    assert_eq!(store.keys_file("one").unwrap(), Some(keys));
    // None of them is a copied field.
    let found = store.account("one").unwrap();
    assert_eq!(format!("{found:?}"), format!("{created:?}"));
    assert_copy_matches_database(&store);
}
