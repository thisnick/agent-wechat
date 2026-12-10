use super::trace::{begins_immediately, first_word_is, rolls_back_to, CLIENT_DATA};
use super::*;
use rusqlite::{ffi, Connection};
use std::{
    ffi::{c_int, c_void},
    panic::{catch_unwind, AssertUnwindSafe},
    ptr::null_mut,
};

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
    assert!(store.counts().snapshot_opens.is_empty(), "{described}");
    assert!(counted.closes.is_empty(), "{described}");
    assert_eq!(counted.write_transaction_count(), 2, "{described}");
    assert_eq!(counted.empty_write_count(), 0, "{described}");
    assert!(
        counted.statements.keys().all(from_store_source),
        "every statement is labelled with the store method that ran it: {described}"
    );

    let before = store.counts();
    drop(store.read_snapshot("one").unwrap());
    let first = store.counts().since(&before);
    let described = first.describe();
    // The first read snapshot also switches both databases to WAL: one
    // autocommit write on each, under the snapshot's caller, although
    // `execute_batch` finalizes the pragma before it ends.
    let switches = first.write_transactions();
    let databases: Vec<_> = switches.keys().map(|t| t.label.database).collect();
    assert_eq!(
        databases,
        [Database::Registry, Database::Control],
        "{described}"
    );
    assert!(
        switches.iter().all(|(t, count)| *count == 1
            && t.kind == TransactionKind::Autocommit
            && from_this_file(&t.label)),
        "{described}"
    );
    assert_eq!(first.empty_write_count(), 0, "{described}");
    let before = store.counts();
    let snapshot = store.read_snapshot("one").unwrap();
    assert!(snapshot.runtime("one", "value").unwrap().is_some());
    drop(snapshot);
    let counted = store.counts().since(&before);
    let described = counted.describe();
    // A read snapshot pins its own registry and control connections, and
    // says so.
    for database in [Database::Registry, Database::Control] {
        assert_eq!(counted.opens_of(database), 1, "{described}");
    }
    assert_eq!(counted.snapshot_opens, counted.opens, "{described}");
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

#[test]
fn a_write_finished_early_is_counted_under_its_own_label() {
    let directory = tempfile::tempdir().unwrap();
    let (counters, db) = counted_database(&directory);
    let label = |caller| Label {
        database: Database::Control,
        caller: Some(caller),
    };
    let returning = "INSERT INTO t(v) VALUES('r') RETURNING id";
    let before = counters.snapshot();
    // `query_row` reads one row and resets the statement before it ends;
    // SQLite finishes the insert and commits it only then.
    let first = Location::caller();
    let call = scope(first);
    db.query_row(returning, [], |r| r.get::<_, i64>(0)).unwrap();
    drop(call);
    let second = Location::caller();
    let call = scope(second);
    db.execute_batch("BEGIN").unwrap();
    db.execute_batch("COMMIT").unwrap();
    drop(call);
    // Nothing runs after this one before the connection closes.
    let third = Location::caller();
    let call = scope(third);
    db.query_row(returning, [], |r| r.get::<_, i64>(0)).unwrap();
    drop(db);
    drop(call);
    let counted = counters.snapshot().since(&before);
    let described = counted.describe();
    let expected = BTreeMap::from([
        (kind(label(first), TransactionKind::Autocommit), 1),
        (kind(label(second), TransactionKind::DeferredRead), 1),
        (kind(label(third), TransactionKind::Autocommit), 1),
    ]);
    assert_eq!(counted.transactions, expected, "{described}");
    let rows = BTreeMap::from([(label(first), 1), (label(third), 1)]);
    assert_eq!(counted.rows_changed, rows, "{described}");
    assert!(counted.empty_writes.is_empty(), "{described}");
    assert!(counted.rollbacks.is_empty(), "{described}");
}

#[test]
fn a_vacuum_is_counted_as_a_write() {
    let directory = tempfile::tempdir().unwrap();
    let (counters, db) = counted_database(&directory);
    db.execute("INSERT INTO t(v) VALUES('a'),('b')", [])
        .unwrap();
    let caller = Location::caller();
    let label = Label {
        database: Database::Control,
        caller: Some(caller),
    };
    let before = counters.snapshot();
    let call = scope(caller);
    db.execute_batch("VACUUM").unwrap();
    drop(call);
    let counted = counters.snapshot().since(&before);
    let described = counted.describe();
    let expected = BTreeMap::from([(kind(label, TransactionKind::Autocommit), 1)]);
    assert_eq!(counted.transactions, expected, "{described}");
    assert!(counted.empty_writes.is_empty(), "{described}");
}

#[test]
fn releasing_the_counted_state_removes_its_hooks() {
    let directory = tempfile::tempdir().unwrap();
    let (counters, db) = counted_database(&directory);
    // SAFETY: the connection is open; clearing the client data makes SQLite
    // pass the counted state to `release` now instead of at close.
    unsafe {
        let name = CLIENT_DATA.as_ptr();
        assert_eq!(
            ffi::sqlite3_set_clientdata(db.handle(), name, null_mut(), None),
            ffi::SQLITE_OK
        );
    }
    assert_eq!(counters.snapshot().closes.values().sum::<u64>(), 1);
    // Setting a hook returns the one it replaces: none is left. (The trace
    // has no such getter.)
    // SAFETY: the connection is open, and no hook is set again.
    unsafe {
        assert!(ffi::sqlite3_commit_hook(db.handle(), None, null_mut()).is_null());
        assert!(ffi::sqlite3_rollback_hook(db.handle(), None, null_mut()).is_null());
    }
}

/// A commit hook that lets every commit go ahead.
unsafe extern "C" fn allow_commit(_: *mut c_void) -> c_int {
    0
}

#[test]
fn attach_leaves_nothing_in_a_hook_slot_set_before_it() {
    static EARLIER: u8 = 0;
    let db = Connection::open_in_memory().unwrap();
    let earlier = std::ptr::addr_of!(EARLIER).cast_mut().cast::<c_void>();
    // SAFETY: the connection is open, and `EARLIER` outlives it.
    unsafe { ffi::sqlite3_commit_hook(db.handle(), Some(allow_commit), earlier) };
    let counted = Counted::new(Default::default(), Database::Control);
    let attached = catch_unwind(AssertUnwindSafe(|| counted.attach(&db)));
    // Debug builds say so; either way neither slot holds the counters' state.
    assert_eq!(attached.is_err(), cfg!(debug_assertions));
    // SAFETY: the connection is open, and no hook is set again.
    unsafe {
        assert!(ffi::sqlite3_commit_hook(db.handle(), None, null_mut()).is_null());
        assert!(ffi::sqlite3_rollback_hook(db.handle(), None, null_mut()).is_null());
    }
}

/// Recovery and clean-up that find nothing to do only read. Each used to run
/// a write that matched nothing, taking the write lock for no change (#988).
#[test]
fn recovery_and_clean_up_with_nothing_to_do_take_no_write_lock() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("data")).unwrap();
    store.create_account("a").unwrap();
    let asset = crate::MediaAssetRecord {
        id: "asset".into(),
        message_id: Some("message".into()),
        variant: "normal".into(),
        kind: "image".into(),
        metadata: serde_json::json!({}),
        plan: vec![1],
        payload: None,
    };
    store.put_media_asset("a", &asset).unwrap();
    let now = chrono::Utc::now().timestamp();
    // The day's first retention pass records the day's marker.
    while store.retention_step("a", now, 0).unwrap().more {}
    let before = store.counts();
    store.clear_runtime("a", "absent").unwrap();
    store.retry_blocked("a").unwrap();
    assert_eq!(store.recover_uncertain_sends("a").unwrap(), 0);
    assert_eq!(store.recover_media_jobs("a").unwrap(), 0);
    store.recover_call_sessions("a").unwrap();
    assert!(!store.retention_step("a", now, 0).unwrap().more);
    // Touched within the day, and missing.
    assert!(store.touch_media_asset("a", "asset").unwrap());
    assert!(!store.touch_media_asset("a", "missing").unwrap());
    let work = store.counts().since(&before);
    let described = work.describe();
    assert_eq!(work.write_transaction_count(), 0, "{described}");
    // A day-old asset is still touched.
    let old = (chrono::Utc::now() - chrono::Duration::days(2)).to_rfc3339();
    let updated_at = |store: &Store| {
        store.control("a", |db| {
            let sql = "SELECT updated_at FROM media_assets WHERE id='asset'";
            Ok(db.query_row(sql, [], |r| r.get::<_, String>(0))?)
        })
    };
    store
        .control("a", |db| {
            db.execute("UPDATE media_assets SET updated_at=?1", [&old])?;
            Ok(())
        })
        .unwrap();
    assert!(store.touch_media_asset("a", "asset").unwrap());
    assert!(updated_at(&store).unwrap() > old);
}

#[test]
fn trace_hook_counts_fullscan_steps_and_autoindex_rows_per_caller() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("data")).unwrap();
    store.create_account("a").unwrap();
    for i in 0..200usize {
        store
            .put_runtime("a", &format!("event:message:m{i:04}"), b"1")
            .unwrap();
        store
            .control("a", |db| {
                db.execute(
                    "INSERT INTO operations(id,kind,state,result_json,created_at,updated_at) \
                     VALUES(?1,'sync','succeeded','{}',?2,?2)",
                    rusqlite::params![format!("op-{i:04}"), format!("2026-01-01T00:00:{i:02}Z")],
                )?;
                Ok(())
            })
            .unwrap();
    }
    let before = store.counts();
    // Indexed prefix query does zero full-table scans.
    let _ = store.runtime_prefix("a", "received-media:", 10).unwrap();
    let indexed = store.counts().since(&before);
    assert!(
        indexed.fullscan_steps.is_empty(),
        "indexed runtime_prefix should have 0 fullscan_steps: {}",
        indexed.describe()
    );

    // Reverted substr() query steps every row in `runtime`.
    let before_scan = store.counts();
    store
        .control("a", |db| {
            let mut q = db.prepare(
                "SELECT key,value FROM runtime WHERE substr(key,1,length(?1))=?1 ORDER BY key LIMIT ?2",
            )?;
            let _ = q
                .query_map(rusqlite::params!["received-media:", 10i64], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(())
        })
        .unwrap();
    let scanned = store.counts().since(&before_scan);
    let scan_steps: u64 = scanned.fullscan_steps.values().sum();
    assert!(
        scan_steps >= 199,
        "reverted substr() scan should record >= 199 fullscan_steps: {}",
        scanned.describe()
    );

    // Unindexed join triggers SQLite's transient automatic index.
    let before_auto = store.counts();
    store
        .control("a", |db| {
            let mut q = db.prepare(
                "SELECT a.id FROM operations a JOIN operations b ON a.created_at=b.updated_at LIMIT 5",
            )?;
            let _ = q
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(())
        })
        .unwrap();
    let auto = store.counts().since(&before_auto);
    let auto_rows: u64 = auto.autoindex_rows.values().sum();
    assert!(
        auto_rows >= 199,
        "unindexed join should record autoindex_rows: {}",
        auto.describe()
    );
}
