use super::trace::{begins_immediately, first_word_is, rolls_back_to};
use super::*;
use rusqlite::Connection;

fn kind(label: Label, kind: TransactionKind) -> TransactionLabel {
    TransactionLabel { label, kind }
}

/// True when `label` names a store call made from this file.
fn from_this_file(label: &Label) -> bool {
    label
        .caller
        .is_some_and(|caller| caller.file().ends_with("store_counts_tests.rs"))
}

/// True when `label` names a store call made in wechat-store's own source,
/// whichever path separator the platform uses.
fn from_store_source(label: &Label) -> bool {
    label.caller.is_some_and(|caller| {
        let path = std::path::Path::new(caller.file());
        let parts: Vec<_> = path.components().map(|part| part.as_os_str()).collect();
        parts
            .windows(2)
            .any(|pair| pair[0] == "wechat-store" && pair[1] == "src")
    })
}

/// A file database in WAL mode, as the store keeps its own, counted as a
/// control database.
fn counted_database(directory: &tempfile::TempDir) -> (Arc<Counters>, Connection) {
    let counters = Arc::<Counters>::default();
    let db = Connection::open(directory.path().join("counted.sqlite")).unwrap();
    Counted::new(counters.clone(), Database::Control).attach(&db);
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT);")
        .unwrap();
    (counters, db)
}

#[test]
fn each_transaction_is_counted_by_kind_with_its_rows() {
    let directory = tempfile::tempdir().unwrap();
    let (counters, mut db) = counted_database(&directory);
    let caller = Location::caller();
    let label = Label {
        database: Database::Control,
        caller: Some(caller),
    };
    let before = counters.snapshot();
    let call = scope(caller);
    // Reading pragmas runs statements but takes no write lock, although
    // SQLite reports `PRAGMA journal_mode` as a statement that may write.
    let _: String = db
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    let _: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    let tx = db.transaction().unwrap();
    tx.execute("INSERT INTO t(v) VALUES('a'),('b')", [])
        .unwrap();
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    tx.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
        .unwrap();
    tx.commit().unwrap();
    let behavior = rusqlite::TransactionBehavior::Immediate;
    db.transaction_with_behavior(behavior)
        .unwrap()
        .commit()
        .unwrap();
    let tx = db.transaction().unwrap();
    tx.execute("UPDATE t SET v='c' WHERE id=99", []).unwrap();
    tx.commit().unwrap();
    db.execute("INSERT INTO t(v) VALUES('d')", []).unwrap();
    db.execute("DELETE FROM t WHERE id=99", []).unwrap();
    db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
        .unwrap();
    let tx = db.transaction().unwrap();
    tx.execute("INSERT INTO t(v) VALUES('e')", []).unwrap();
    tx.rollback().unwrap();
    let savepoint = db.savepoint().unwrap();
    savepoint
        .execute("UPDATE t SET v='f' WHERE id=1", [])
        .unwrap();
    savepoint.commit().unwrap();
    drop(call);
    let counted = counters.snapshot().since(&before);
    let described = counted.describe();
    // Two pragmas; BEGIN, INSERT, COMMIT; BEGIN, SELECT, COMMIT; BEGIN,
    // COMMIT; BEGIN, UPDATE, COMMIT; INSERT; DELETE; SELECT; BEGIN, INSERT,
    // ROLLBACK; SAVEPOINT, UPDATE, RELEASE.
    assert_eq!(
        counted.statements,
        BTreeMap::from([(label, 22)]),
        "{described}"
    );
    let expected = BTreeMap::from([
        (kind(label, TransactionKind::DeferredRead), 1),
        (kind(label, TransactionKind::DeferredWrite), 4),
        (kind(label, TransactionKind::Immediate), 1),
        (kind(label, TransactionKind::Autocommit), 2),
    ]);
    assert_eq!(counted.transactions, expected, "{described}");
    // Two, one and one inserted and one updated; the rolled-back row does
    // not count.
    assert_eq!(
        counted.rows_changed,
        BTreeMap::from([(label, 4)]),
        "{described}"
    );
    // The empty BEGIN IMMEDIATE, the UPDATE and the DELETE that matched nothing.
    assert_eq!(
        counted.empty_writes,
        BTreeMap::from([(label, 3)]),
        "{described}"
    );
    assert_eq!(
        counted.rollbacks,
        BTreeMap::from([(label, 1)]),
        "{described}"
    );
    assert_eq!(counted.write_transaction_count(), 7, "{described}");
    assert!(counted.opens.is_empty() && counted.closes.is_empty());
}

#[test]
fn opens_closes_and_statements_outside_a_store_call_are_labelled() {
    let directory = tempfile::tempdir().unwrap();
    let (counters, db) = counted_database(&directory);
    let outside = Label {
        database: Database::Control,
        caller: None,
    };
    // Creating the table is a write that changes no row but writes pages, so
    // it is not empty.
    let counted = counters.snapshot();
    assert_eq!(counted.opens, BTreeMap::from([(outside, 1)]));
    assert_eq!(counted.statements, BTreeMap::from([(outside, 2)]));
    assert_eq!(counted.empty_write_count(), 0, "{}", counted.describe());
    let caller = Location::caller();
    let closing = scope(caller);
    // An inner scope does not replace the outer store call.
    let inner = scope(Location::caller());
    drop(db);
    drop(inner);
    drop(closing);
    let label = Label {
        database: Database::Control,
        caller: Some(caller),
    };
    assert_eq!(counters.snapshot().closes, BTreeMap::from([(label, 1)]));
    assert_eq!(
        label.to_string(),
        format!("control.sqlite from {caller}"),
        "labels name the database and the store call"
    );
    assert_eq!(outside.to_string(), "control.sqlite outside a store call");
}

#[test]
fn a_store_reuses_its_control_connection_and_counts_read_snapshots() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    let opens = store.counts().opens;
    // A new registry is checked on a copy before it is opened in place.
    assert_eq!(opens.values().sum::<u64>(), 2, "{opens:?}");
    let (label, _) = opens.first_key_value().unwrap();
    assert_eq!(label.database, Database::Registry);
    assert!(from_this_file(label), "{label}");
    store.create_account("one").unwrap();
    store.put_runtime("one", "value", b"one").unwrap();
    let before = store.counts();
    for value in [b"two", b"tri"] {
        store.put_runtime("one", "value", value).unwrap();
        assert!(store.runtime("one", "value").unwrap().is_some());
    }
    let counted = store.counts().since(&before);
    let described = counted.describe();
    // The control connection stays open between calls (#890, #891).
    assert_eq!(counted.opens_of(Database::Control), 0, "{described}");
    assert!(counted.closes.is_empty(), "{described}");
    assert_eq!(counted.write_transaction_count(), 2, "{described}");
    assert_eq!(counted.empty_write_count(), 0, "{described}");
    assert!(
        counted.statements.keys().all(from_store_source),
        "every statement is labelled with the store method that ran it: {described}"
    );

    // The first read snapshot also switches both databases to WAL.
    drop(store.read_snapshot("one").unwrap());
    let before = store.counts();
    let snapshot = store.read_snapshot("one").unwrap();
    assert!(snapshot.runtime("one", "value").unwrap().is_some());
    drop(snapshot);
    let counted = store.counts().since(&before);
    let described = counted.describe();
    // A read snapshot pins its own registry and control connections.
    for database in [Database::Registry, Database::Control] {
        assert_eq!(counted.opens_of(database), 1, "{described}");
    }
    assert!(counted.opens.keys().all(from_this_file), "{described}");
    assert_eq!(counted.closes.values().sum::<u64>(), 2, "{described}");
    assert_eq!(counted.write_transaction_count(), 0, "{described}");
    // Each pinned connection's read transaction is still open when the
    // snapshot is dropped.
    assert_eq!(counted.abandoned.values().sum::<u64>(), 2, "{described}");
    assert!(counted.rollbacks.is_empty(), "{described}");
}

#[test]
fn failed_writes_and_writes_that_change_nothing_are_told_apart() {
    let directory = tempfile::tempdir().unwrap();
    let (counters, db) = counted_database(&directory);
    let caller = Location::caller();
    let label = Label {
        database: Database::Control,
        caller: Some(caller),
    };
    // Another connection holds the write lock while the counted one tries
    // to take it.
    let holder = Connection::open(directory.path().join("counted.sqlite")).unwrap();
    db.busy_timeout(std::time::Duration::ZERO).unwrap();
    let before = counters.snapshot();
    let call = scope(caller);
    db.execute("INSERT INTO t(id, v) VALUES(1, 'a')", [])
        .unwrap();
    // A constraint error after the write lock was taken rolls back.
    assert!(db
        .execute("INSERT INTO t(id, v) VALUES(1, 'b')", [])
        .is_err());
    // DDL that finds nothing to do takes no write lock.
    db.execute_batch("CREATE TABLE IF NOT EXISTS t(id INTEGER PRIMARY KEY, v TEXT)")
        .unwrap();
    db.execute_batch("DROP TABLE IF EXISTS missing").unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    // Neither of these gets the write lock, so neither is a transaction.
    assert!(db.execute_batch("BEGIN IMMEDIATE").is_err());
    assert!(db
        .execute("INSERT INTO t(id, v) VALUES(2, 'c')", [])
        .is_err());
    holder.execute_batch("COMMIT").unwrap();
    drop(call);
    let counted = counters.snapshot().since(&before);
    let described = counted.describe();
    assert_eq!(counted.statement_count(), 6, "{described}");
    let expected = BTreeMap::from([(kind(label, TransactionKind::Autocommit), 2)]);
    assert_eq!(counted.transactions, expected, "{described}");
    assert_eq!(
        counted.rows_changed,
        BTreeMap::from([(label, 1)]),
        "{described}"
    );
    assert_eq!(
        counted.rollbacks,
        BTreeMap::from([(label, 1)]),
        "{described}"
    );
    assert!(counted.empty_writes.is_empty(), "{described}");
}

#[test]
fn a_dropped_savepoint_and_a_transaction_open_at_close_commit_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let (counters, mut db) = counted_database(&directory);
    let caller = Location::caller();
    let label = Label {
        database: Database::Control,
        caller: Some(caller),
    };
    let before = counters.snapshot();
    let call = scope(caller);
    // Dropping a savepoint rolls back to it, then releases it.
    let savepoint = db.savepoint().unwrap();
    savepoint
        .execute("INSERT INTO t(v) VALUES('undone')", [])
        .unwrap();
    drop(savepoint);
    // A savepoint rolled back and then changed again commits the change.
    let mut savepoint = db.savepoint().unwrap();
    savepoint
        .execute("INSERT INTO t(v) VALUES('undone')", [])
        .unwrap();
    savepoint.rollback().unwrap();
    savepoint
        .execute("INSERT INTO t(v) VALUES('kept')", [])
        .unwrap();
    savepoint.commit().unwrap();
    // A read transaction left open is rolled back when the connection closes.
    db.execute_batch("BEGIN").unwrap();
    db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
        .unwrap();
    drop(db);
    drop(call);
    let counted = counters.snapshot().since(&before);
    let described = counted.describe();
    let expected = BTreeMap::from([
        (kind(label, TransactionKind::DeferredRead), 1),
        (kind(label, TransactionKind::DeferredWrite), 2),
    ]);
    assert_eq!(counted.transactions, expected, "{described}");
    assert_eq!(
        counted.rollbacks,
        BTreeMap::from([(label, 1)]),
        "{described}"
    );
    assert_eq!(
        counted.rows_changed,
        BTreeMap::from([(label, 1)]),
        "{described}"
    );
    assert_eq!(
        counted.abandoned,
        BTreeMap::from([(label, 1)]),
        "{described}"
    );
    assert!(counted.empty_writes.is_empty(), "{described}");
    assert_eq!(counted.closes, BTreeMap::from([(label, 1)]), "{described}");
}

#[test]
fn transaction_statements_are_recognised_by_their_first_words() {
    assert!(begins_immediately(b"BEGIN IMMEDIATE"));
    assert!(begins_immediately(b"  begin exclusive;"));
    assert!(!begins_immediately(b"BEGIN DEFERRED"));
    assert!(!begins_immediately(b"BEGIN"));
    assert!(!begins_immediately(b"SAVEPOINT immediate"));
    assert!(first_word_is(b"COMMIT", &["COMMIT", "END"]));
    assert!(first_word_is(b"\n release _rusqlite_sp", &["RELEASE"]));
    assert!(!first_word_is(b"ROLLBACK", &["COMMIT", "END", "RELEASE"]));
    assert!(!first_word_is(b"", &["COMMIT"]));
    assert!(rolls_back_to(b"ROLLBACK TO _rusqlite_sp", b"_rusqlite_sp"));
    assert!(rolls_back_to(
        b"rollback transaction to savepoint sp;",
        b"SP"
    ));
    assert!(!rolls_back_to(b"ROLLBACK TO other", b"sp"));
    assert!(!rolls_back_to(b"ROLLBACK", b"sp"));
    assert!(!rolls_back_to(b"RELEASE sp", b"sp"));
}
