use super::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use wechat_core::LoopKind;
use wechat_store::{AdmissionCounts, Database, Label, TransactionKind};

const TOKEN: &str = "synthetic-local-token-01234567890123456789";

/// Serves `hub_router` on a loopback port and returns its address.
async fn serve(core: Arc<Core>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, hub_router(core, TOKEN)).await });
    format!("http://{address}")
}

/// Every file under `root` with its size.
fn files(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut found = vec![];
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let metadata = entry.metadata().unwrap();
        if metadata.is_dir() {
            found.extend(files(&entry.path()));
        } else {
            found.push((entry.path(), metadata.len()));
        }
    }
    found.sort();
    found
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hub_reports_its_counts_to_its_token_and_writes_nothing() {
    let scratch = wechat_platform::private_tempdir("simulator-counts-").unwrap();
    let store = Arc::new(wechat_store::Store::open(&scratch.path().join("hub")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    drop(core.lock_account("one").await.unwrap());
    let endpoint = serve(core.clone()).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("{endpoint}{COUNTS_PATH}");

    let refused = client.get(&url).send().await.unwrap();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    let wrong = client.get(&url).bearer_auth("x".repeat(40));
    assert_eq!(
        wrong.send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let (before, on_disk) = (core.store.counts(), files(scratch.path()));
    let response = client.get(&url).bearer_auth(TOKEN).send().await.unwrap();
    let report: CountsReport = response.error_for_status().unwrap().json().await.unwrap();
    // Reading the counts does no store work and changes no file.
    assert_eq!(core.store.counts(), before);
    assert_eq!(files(scratch.path()), on_disk);
    assert_eq!(report, CountsReport::of(&core));

    // Opening the store and creating the account opened the registry and
    // wrote to it; the lock taken above is counted under this file.
    let registry = |c: &&Count| c.label.starts_with("registry.sqlite");
    assert!(report
        .store
        .opens
        .iter()
        .filter(registry)
        .any(|c| c.count > 0));
    assert!(report.store.statements.iter().all(|c| c.count > 0));
    assert!(report.store.transactions.iter().any(|t| t.writes));
    let here: Vec<_> = (report.account_locks.iter())
        .filter(|c| c.label.contains("counts_tests.rs"))
        .collect();
    assert_eq!(here.len(), 1, "{:?}", report.account_locks);
    assert_eq!(here[0].count, 1);
    // No loop has run: this core started no workers.
    assert_eq!(report.loops, LoopReport::default());
    assert_eq!(report.loops_before, LoopReport::default());
    // Nor has any sync work.
    assert!(report.sync.is_empty());

    // Every other path reaches the daemon's API, which checks its own token.
    let health = client
        .get(format!("{endpoint}/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    let status = client
        .get(format!("{endpoint}/v1/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(status.status(), StatusCode::UNAUTHORIZED);
    let status = client
        .get(format!("{endpoint}/v1/status"))
        .bearer_auth(TOKEN);
    assert_eq!(status.send().await.unwrap().status(), StatusCode::OK);
}

#[test]
fn transactions_say_whether_they_took_the_write_lock() {
    let label = Label {
        database: Database::Control,
        caller: None,
    };
    let mut store = StoreCounts::default();
    for (kind, count) in [
        (TransactionKind::DeferredRead, 2),
        (TransactionKind::Immediate, 1),
        (TransactionKind::Autocommit, 3),
    ] {
        store
            .transactions
            .insert(TransactionLabel { label, kind }, count);
    }
    store.empty_writes.insert(label, 1);
    let locks = BTreeMap::from([("locker", 4)]);
    let none = LoopSnapshot::default();
    let report = CountsReport::new(&none, &store, &locks, &none);
    let transaction = |kind: &str, writes, count| TransactionCount {
        label: "control.sqlite outside a store call".into(),
        kind: kind.into(),
        writes,
        count,
    };
    assert_eq!(
        report.store.transactions,
        [
            transaction("deferred read", false, 2),
            transaction("immediate", true, 1),
            transaction("autocommit write", true, 3),
        ]
    );
    let count = |label: &str, count| Count {
        label: label.into(),
        count,
    };
    assert_eq!(
        report.store.empty_writes,
        [count("control.sqlite outside a store call", 1)]
    );
    assert_eq!(report.account_locks, [count("locker", 4)]);
}

/// The names `scripts/smoke/soak.mjs` and `simulator.mjs` read, with one
/// entry of each kind so the fields inside an entry are pinned too.
#[test]
fn the_report_keeps_the_field_names_the_soak_reads() {
    let label = Label {
        database: Database::Registry,
        caller: None,
    };
    let one = BTreeMap::from([(label, 1)]);
    let store = StoreCounts {
        opens: one.clone(),
        snapshot_opens: one.clone(),
        closes: one.clone(),
        statements: one.clone(),
        transactions: BTreeMap::from([(
            TransactionLabel {
                label,
                kind: TransactionKind::Immediate,
            },
            1,
        )]),
        rows_changed: one.clone(),
        empty_writes: one.clone(),
        rollbacks: one.clone(),
        abandoned: one.clone(),
        fullscan_steps: one.clone(),
        autoindex_rows: one.clone(),
        admission: AdmissionCounts {
            raw_fd_opens: one.clone(),
            raw_fd_closes_while_open: one.clone(),
            validation_copies: one.clone(),
            control_evictions: one,
        },
    };
    let loops = BTreeMap::from([(LoopKind::EventStream, 1)]);
    let loops = LoopSnapshot {
        started: loops.clone(),
        busy: loops.clone(),
        running: loops,
    };
    let before = BTreeMap::from([(LoopKind::Worker, 2)]);
    let before = LoopSnapshot {
        started: before.clone(),
        busy: before.clone(),
        running: before,
    };
    let locks = BTreeMap::from([("crates/wechat-core/src/push.rs:174:34", 1)]);
    let mut report = CountsReport::new(&before, &store, &locks, &loops);
    // `scripts/smoke/simulator.mjs` reads the sync batches.
    report.sync = vec![Count {
        label: "syncBatch".into(),
        count: 1,
    }];
    report.position_saves.saves = vec![Count {
        label: "login_configv2 from crates/a.rs:1:2".into(),
        count: 3,
    }];
    let reads = StatementReads {
        runs: 2,
        rows: 3,
        fullscan_steps: 0,
        vm_steps: 40,
    };
    report.profile = ProfileReport::new(&ProfileCounts {
        opens: BTreeMap::from([("contact.db".into(), 1)]),
        statements: BTreeMap::from([("contact.db: SELECT 1".into(), reads)]),
    });
    let report = serde_json::to_value(report).unwrap();
    let entry = json!([{"label": "registry.sqlite outside a store call", "count": 1}]);
    let transaction = json!([{
        "label": "registry.sqlite outside a store call",
        "kind": "immediate",
        "writes": true,
        "count": 1,
    }]);
    let admission = json!({
        "rawFdOpens": entry, "rawFdClosesWhileOpen": entry,
        "validationCopies": entry, "controlEvictions": entry,
    });
    let store = json!({
        "opens": entry, "snapshotOpens": entry, "closes": entry, "statements": entry,
        "transactions": transaction, "rowsChanged": entry, "emptyWrites": entry,
        "rollbacks": entry, "abandoned": entry,
        "queries": {
            "fullscanSteps": entry,
            "autoindexRows": entry,
            "executedSql": [],
        },
        "admission": admission,
    });
    let lock = json!([{"label": "crates/wechat-core/src/push.rs:174:34", "count": 1}]);
    let stream = json!([{"label": "eventStream", "count": 1}]);
    let loops = json!({"started": stream, "busy": stream, "running": stream});
    let worker = json!([{"label": "worker", "count": 2}]);
    let before = json!({"started": worker, "busy": worker, "running": worker});
    let expected = json!({
        "loopsBefore": before, "store": store, "accountLocks": lock,
        "sync": [{"label": "syncBatch", "count": 1}], "loops": loops,
        "positionSaves": {
            "saves": [{"label": "login_configv2 from crates/a.rs:1:2", "count": 3}],
            "writtenBytes": [], "fileBytes": [], "journalBytes": [],
        },
        "profile": {
            "opens": [{"label": "contact.db", "count": 1}],
            "runs": [{"label": "contact.db: SELECT 1", "count": 2}],
            "rows": [{"label": "contact.db: SELECT 1", "count": 3}],
            "fullscanSteps": [],
            "vmSteps": [{"label": "contact.db: SELECT 1", "count": 40}],
        },
        "readersPerAccount": 4,
    });
    assert_eq!(report, expected);
}
