use rusqlite::{params, Connection};
use serde_json::json;
use wechat_store::{
    query_plan_guard::{check_query_plans, ObservedQuery},
    unix_seconds, Database, Store,
};

fn observed(database: &str, label: &str, sql: &str) -> ObservedQuery {
    ObservedQuery {
        database: database.to_owned(),
        label: label.to_owned(),
        sql: sql.to_owned(),
    }
}

#[test]
fn executed_sql_across_store_operations_has_no_disallowed_plans() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("hub")).unwrap();
    store.create_account("a").unwrap();
    let _ = store.accounts().unwrap();
    let _ = store.account("a").unwrap();
    let tok = store
        .issue_token(
            "guard",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            &["a".into()],
            &["read".into()],
            None,
        )
        .unwrap();
    let _ = store.access_tokens().unwrap();
    store
        .touch_token_last_used(&tok.id, unix_seconds())
        .unwrap();
    let _ = store.revoke_token(&tok.id).unwrap();
    let _ = store.account_settings("a").unwrap();

    // Runtime & #1212 prefix queries
    store.put_runtime("a", "desired", b"connected").unwrap();
    let _ = store.runtime("a", "desired").unwrap();
    let _ = store.runtime_while_signed_in("a", "desired").unwrap();
    let _ = store.runtime_prefix("a", "received-media:", 10).unwrap();
    let _ = store.runtime_prefix("a", "received-voice:", 10).unwrap();
    let _ = store.runtime_prefix("a", "\u{10FFFF}", 10).unwrap();
    let _ = store.big_xml_jobs("a").unwrap();
    let _ = store.pending_reads("a").unwrap();
    let _ = store.pending_read_intents("a").unwrap();
    let _ = store.pending_metadata("a").unwrap();
    let _ = store.incoming_group_refreshes("a").unwrap();

    // Sync staging, events, outbox, media, recalls, mutations, retention
    store
        .stage_sync("a", "batch-1", b"sealed", b"cur1")
        .unwrap();
    let _ = store.pending_sync("a").unwrap();
    let _ = store.pending_sync_count("a").unwrap();
    let _ = store.blocked_sync_count("a").unwrap();
    store.finish_sync("a", "batch-1").unwrap();
    let _ = store.events("a", 0, 50).unwrap();
    let _ = store.pending_text_projections("a").unwrap();
    let _ = store
        .media_source_ids_with_prefix("a", "preview:", 50)
        .unwrap();
    let _ = store.queued_media_jobs("a").unwrap();
    let _ = store.pending_media_projections("a").unwrap();
    store
        .create_media_job(
            "a",
            "job-proj",
            "send:proj-guard",
            &"0".repeat(64),
            "send",
            &json!({}),
            b"p",
        )
        .unwrap();
    assert!(store.claim_media_job("a", "job-proj").unwrap());
    let _ = store.running_continuable_send_jobs("a").unwrap();
    store
        .create_media_job(
            "a",
            "job-fence",
            "send:fence-guard",
            &"0".repeat(64),
            "send",
            &json!({}),
            b"p",
        )
        .unwrap();
    assert!(store.claim_media_job("a", "job-fence").unwrap());
    let mut fence_row = store.media_job("a", "job-fence").unwrap();
    fence_row.phase = "uploading".into();
    store.save_media_job("a", &fence_row).unwrap();
    store
        .put_runtime("a", "logged-out", b"qpg-logout-epoch")
        .unwrap();
    store
        .put_runtime("a", "logout-epoch", b"qpg-logout-epoch")
        .unwrap();
    store
        .commit_login_authorization("a", b"qpg-state", Some(b"qpg-logout-epoch"), "qpg-gen")
        .unwrap();
    let _ = store.cancel_media_job("a", "job-proj").unwrap();
    let _ = store.recover_media_jobs("a").unwrap();
    let cancelled = store.media_job("a", "job-proj").unwrap();
    let _ = store
        .save_media_job_projection(
            "a",
            &cancelled,
            wechat_store::MediaJobProjection {
                profile_projection: "not_applicable",
                message_ids: &[],
                official_media_writeback: "unsupported",
            },
        )
        .unwrap();
    let _ = store.retry_media_job("a", "job-proj").unwrap();
    assert!(store.claim_media_job("a", "job-proj").unwrap());
    let _ = store.pause_media_job_on_stop("a", "job-proj").unwrap();
    exercise_reserved_file_continue_queries(&store);
    let _ = store.media_assets("a", "msg-1").unwrap();
    let _ = store.pending_recall_projections("a").unwrap();
    let _ = store.pending_recall_markers("a").unwrap();
    let _ = store.projecting_group_mutations("a").unwrap();
    let _ = store.retention_step("a", unix_seconds(), 200).unwrap();
    let _ = store
        .recreatable_plan_candidates_after("a", unix_seconds(), "", 50)
        .unwrap();
    let _ = store
        .delete_recreatable_media_asset("a", "asset_missing", "2020-01-01T00:00:00Z", b"")
        .unwrap();

    // Logout path
    store.put_runtime("a", "logged-out", b"1").unwrap();
    store.forget_authorization("a").unwrap();

    let executed = store.executed_sql();
    assert!(
        !executed.is_empty(),
        "trace hook should capture executed SQL statements"
    );
    let observed_queries: Vec<ObservedQuery> = executed.iter().map(ObservedQuery::from).collect();
    let findings = check_query_plans(&observed_queries).unwrap();
    assert!(
        findings.is_empty(),
        "disallowed query plan(s) found:\n{}",
        findings
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn exercise_reserved_file_continue_queries(store: &Store) {
    store
        .create_media_job(
            "a",
            "job-reserved-qpg",
            "send:reserved-qpg",
            &"0".repeat(64),
            "send",
            &json!({}),
            b"p",
        )
        .unwrap();
    assert!(store.claim_media_job("a", "job-reserved-qpg").unwrap());
    let mut job_up = store.media_job("a", "job-reserved-qpg").unwrap();
    job_up.phase = "uploading".into();
    store.save_media_job("a", &job_up).unwrap();
    let _ = store
        .pause_reserved_file_send_on_stop("a", "job-reserved-qpg")
        .unwrap();
    assert!(store.claim_media_job("a", "job-reserved-qpg").unwrap());
    let mut job_fail = store.media_job("a", "job-reserved-qpg").unwrap();
    job_fail.state = "failed".into();
    job_fail.retryable = true;
    job_fail.error_code = Some("media_storage_full".into());
    store.save_media_job("a", &job_fail).unwrap();
    let _ = store
        .retry_reserved_uploading_media_job("a", "job-reserved-qpg")
        .unwrap();
}

#[test]
fn plan_guard_catches_reverted_full_scan_and_names_table_and_function() {
    let reverted = vec![
        observed(
            "control.sqlite",
            "control.sqlite from crates/wechat-store/src/operations.rs:515:9",
            "SELECT key,value FROM runtime WHERE substr(key,1,length(?1))=?1 ORDER BY key LIMIT ?2",
        ),
        observed(
            "control.sqlite",
            "control.sqlite from crates/wechat-store/src/outbox.rs:84:9",
            "SELECT substr(key,14),value FROM runtime WHERE key LIKE 'read-pending:%' ORDER BY key LIMIT 100",
        ),
        observed(
            "control.sqlite",
            "control.sqlite from crates/wechat-store/src/media.rs:457:9",
            "SELECT id FROM media_sources WHERE substr(id,1,length(?1))=?1 ORDER BY id LIMIT ?2",
        ),
        observed(
            "control.sqlite",
            "control.sqlite from crates/wechat-store/src/operations.rs:515:9",
            "SELECT a.id FROM operations a JOIN operations b ON a.created_at=b.updated_at",
        ),
        // Regression check: `retention_step` and `retention_step_with_budget`
        // allowlists must NEVER permit scanning `runtime` or a correlated
        // `media_jobs` scan inside a `media_assets` query.
        observed(
            "control.sqlite",
            &label_inside_fn("crates/wechat-store/src/retention.rs", "pub fn retention_step("),
            "SELECT key FROM runtime WHERE key LIKE 'skipped-control:%'",
        ),
        observed(
            "control.sqlite",
            &label_inside_fn("crates/wechat-store/src/retention.rs", "pub fn retention_step("),
            "SELECT id FROM media_assets a WHERE NOT EXISTS(SELECT 1 FROM media_jobs j WHERE json_extract(j.data_json,'$.assetId')=a.id)",
        ),
        observed(
            "control.sqlite",
            &label_inside_fn(
                "crates/wechat-store/src/retention_trim.rs",
                "pub(super) fn retention_step_with_budget(",
            ),
            "SELECT key FROM runtime WHERE key LIKE 'skipped-control:%'",
        ),
        observed(
            "control.sqlite",
            &label_inside_fn(
                "crates/wechat-store/src/retention_trim.rs",
                "pub(super) fn retention_step_with_budget(",
            ),
            "SELECT id FROM media_assets a WHERE NOT EXISTS(SELECT 1 FROM media_jobs j WHERE json_extract(j.data_json,'$.assetId')=a.id)",
        ),
    ];
    let findings = check_query_plans(&reverted).unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f.issue == "SCAN" && f.table == "runtime" && f.sql.contains("substr(key")),
        "missing substr(key) SCAN finding: {findings:#?}"
    );
    assert!(
        findings.iter().any(|f| f.issue == "SCAN"
            && f.table == "runtime"
            && f.sql.contains("LIKE 'read-pending:%'")),
        "missing LIKE SCAN finding: {findings:#?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f.issue == "SCAN" && f.table == "media_sources"),
        "missing media_sources SCAN finding: {findings:#?}"
    );
    assert!(
        findings.iter().any(|f| f.issue == "AUTOMATIC_INDEX"),
        "missing AUTOMATIC_INDEX finding: {findings:#?}"
    );
    for fn_name in ["retention_step", "retention_step_with_budget"] {
        assert!(
            findings.iter().any(|f| f.function == fn_name
                && f.issue == "SCAN"
                && f.table == "runtime"
                && f.sql.contains("LIKE 'skipped-control:%'")),
            "{fn_name} must not allow SCAN runtime: {findings:#?}"
        );
        assert!(
            findings.iter().any(|f| f.function == fn_name
                && f.issue == "SCAN"
                && f.table == "media_jobs"
                && f.sql.contains("FROM media_assets")),
            "{fn_name} must not allow correlated SCAN media_jobs inside media_assets query: {findings:#?}"
        );
    }
}

fn label_inside_fn(rel_path: &str, signature: &str) -> String {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();
    let full = workspace_root.join(rel_path);
    let source = std::fs::read_to_string(&full)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", full.display()));
    let line = source
        .lines()
        .enumerate()
        .find_map(|(idx, line)| line.contains(signature).then_some(idx + 2))
        .unwrap_or_else(|| panic!("missing `{signature}` in {}", full.display()));
    format!("control.sqlite from {rel_path}:{line}:9")
}

#[test]
fn large_store_hot_queries_do_zero_full_scans_and_zero_autoindex() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    {
        let store = Store::open(&hub).unwrap();
        store.create_account("a").unwrap();
        store.put_runtime("a", "desired", b"connected").unwrap();
        store.close().unwrap();
    }
    let db_path = hub.join("accounts/a/agent/control.sqlite");
    let now = chrono::Utc::now().to_rfc3339();
    {
        let mut db = Connection::open(&db_path).unwrap();
        let tx = db.transaction().unwrap();
        {
            let mut ins_rt = tx
                .prepare("INSERT INTO runtime(key,value) VALUES(?1,?2)")
                .unwrap();
            for i in 0..50_000usize {
                ins_rt
                    .execute(params![format!("projected:b{i:06}:0"), b"x".as_slice()])
                    .unwrap();
            }
            let mut ins_ms = tx
                .prepare(
                    "INSERT INTO media_sources(\
                        id,name,media_type,byte_length,sha256,payload,created_at\
                     ) VALUES(?1,'x.bin','application/octet-stream',0,'',x'',?2)",
                )
                .unwrap();
            for i in 0..5_000usize {
                ins_ms.execute(params![format!("src:{i:06}"), now]).unwrap();
            }
            let mut ins_ma = tx
                .prepare(
                    "INSERT INTO media_assets(\
                        id,message_id,variant,kind,metadata_json,plan,payload,\
                        updated_at,payload_file,profile_key\
                     ) VALUES(?1,?2,'original','image',?3,x'01',NULL,?4,NULL,'pk')",
                )
                .unwrap();
            for i in 0..5_000usize {
                let id = format!("asset_{i:06}");
                let msg = format!("msg_{i:06}");
                let meta = json!({
                    "id": id,
                    "accountId": "a",
                    "messageId": msg,
                    "kind": "image",
                    "variant": "original",
                    "state": "available",
                    "officialWriteback": "complete"
                })
                .to_string();
                ins_ma.execute(params![id, msg, meta, now]).unwrap();
            }
        }
        tx.commit().unwrap();
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }

    let store = Store::open_existing(&hub).unwrap();
    // Warm the cached control connection before taking the baseline snapshot.
    let _ = store.runtime("a", "desired").unwrap();
    let before = store.counts();

    let _ = store.runtime_prefix("a", "received-media:", 1).unwrap();
    let _ = store.runtime_prefix("a", "received-voice:", 1).unwrap();
    let _ = store.big_xml_jobs("a").unwrap();
    let _ = store.pending_reads("a").unwrap();
    let _ = store.pending_read_intents("a").unwrap();
    let _ = store.pending_metadata("a").unwrap();
    let _ = store
        .media_source_ids_with_prefix("a", "preview:", 50)
        .unwrap();
    let _ = store.incoming_group_refreshes("a").unwrap();
    let _ = store.pending_sync("a").unwrap();
    let _ = store.pending_sync_count("a").unwrap();
    let _ = store.queued_media_jobs("a").unwrap();
    let _ = store.media_assets("a", "msg_000042").unwrap();
    let _ = store.events("a", 0, 50).unwrap();

    let delta = store.counts().since(&before);
    assert!(
        delta.autoindex_rows.is_empty(),
        "unexpected SQLite autoindex rows: {}",
        delta.describe()
    );
    let control_fullscans: Vec<_> = delta
        .fullscan_steps
        .iter()
        .filter(|(label, _)| label.database == Database::Control)
        .collect();
    assert!(
        control_fullscans.is_empty(),
        "hot queries on 50k-row control.sqlite ran full-table scans: {control_fullscans:#?}"
    );
}

#[test]
fn prefix_queries_match_like_wildcards_literally() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(&temp.path().join("hub")).unwrap();
    store.create_account("a").unwrap();
    for key in [
        "p_1%:hit",
        "p_1%:hit2",
        "pX1%:miss-wildcard-underscore",
        "p_1ZZZ:miss-wildcard-percent",
        "p_1&other",
    ] {
        store.put_runtime("a", key, b"v").unwrap();
    }
    let matched: Vec<String> = store
        .runtime_prefix("a", "p_1%:", 10)
        .unwrap()
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert_eq!(matched, vec!["p_1%:hit", "p_1%:hit2"]);
}
