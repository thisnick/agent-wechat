use super::*;
use crate::Database;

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
