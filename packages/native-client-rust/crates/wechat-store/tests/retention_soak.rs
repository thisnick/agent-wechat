//! Count-based sidecar retention soak tests (run on every PR).
//!
//! Seeds realistic high-count multi-group workloads — exceeding
//! `RECENT_MESSAGE_BATCHES`, the skipped-control per-form cap, and the
//! sidecar-only media cache cap — and advances retention across simulated
//! calendar offsets without wall-clock sleeps. Every assertion failure names
//! the offending table or `wx store usage` runtime family prefix and the code
//! that writes it.
use rusqlite::{params, Connection};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use wechat_store::{
    audit_runtime, read_storage_usage, runtime_family_name, runtime_keys, unix_seconds,
    RetentionStep, Store, RECENT_MESSAGE_BATCHES, SIDECAR_MEDIA_MAX_COUNT,
    SKIPPED_CONTROL_PER_FORM, SKIPPED_CONTROL_TOTAL,
};

const DAY: i64 = 86_400;

fn run_retention_to_completion(store: &Store, account: &str, now: i64) -> (RetentionStep, usize) {
    let mut total = RetentionStep::default();
    let mut after = 0;
    for steps in 1..=10_000 {
        let step = store.retention_step(account, now, after).unwrap();
        total.add(&step);
        after = step.runtime_after;
        if !step.more {
            return (total, steps);
        }
    }
    panic!("retention did not finish within 10_000 steps");
}

fn writer_for_family(family: &str) -> &'static str {
    match family {
        "event:thread-fold" => "crates/wechat-core/src/groups.rs (project_group_mutation)",
        "event:openim-contact" => {
            "crates/wechat-core/src/openim_projection.rs (project_openim_contact)"
        }
        "event:thread-openim" => {
            "crates/wechat-core/src/openim_projection.rs (project_openim_thread)"
        }
        "openim-flag-change" => {
            "crates/wechat-core/src/openim_projection.rs (set_openim_flag_change)"
        }
        "apply-origin" => "crates/wechat-store/src/operations.rs (stage_sync_if_new)",
        "projected" => "crates/wechat-core/src/sync_commands.rs (apply_sync_command)",
        "event:message" => "crates/wechat-core/src/message_commit.rs (commit_message)",
        "job-event" => "crates/wechat-store/src/media.rs (job_event)",
        "contact-notifications" | "contact-pinning" | "contact-pinning-time" => {
            "crates/wechat-core/src/metadata.rs (contact phase markers)"
        }
        "incoming-group-receipt" | "incoming-group-done" | "incoming-group-superseded" => {
            "crates/wechat-core/src/incoming_groups.rs"
        }
        "metadata-wire" => "crates/wechat-core/src/metadata.rs (retain_contact_wire)",
        "skipped-control" => "crates/wechat-core/src/sync_projection.rs (record_skipped_control)",
        "sync-control" => "crates/wechat-core/src/sync_projection.rs (retain_sync_control)",
        "favorite-skipped" => "crates/wechat-core/src/favorites.rs (record_skipped_favorite)",
        _ => "crates/wechat-store/src/runtime_keys.rs (register family and locate writer)",
    }
}

fn runtime_family_counts(db: &Connection) -> BTreeMap<String, i64> {
    let mut query = db.prepare("SELECT key FROM runtime").unwrap();
    let mut rows = query.query([]).unwrap();
    let mut counts = BTreeMap::new();
    while let Some(row) = rows.next().unwrap() {
        let key: String = row.get(0).unwrap();
        *counts.entry(runtime_family_name(&key)).or_insert(0) += 1;
    }
    counts
}

fn unknown_runtime_families(db: &Connection) -> BTreeMap<String, (i64, String)> {
    let mut query = db.prepare("SELECT key FROM runtime").unwrap();
    let mut rows = query.query([]).unwrap();
    let mut unknown = BTreeMap::new();
    while let Some(row) = rows.next().unwrap() {
        let key: String = row.get(0).unwrap();
        if matches!(
            runtime_keys::runtime_kind(&key),
            runtime_keys::RuntimeLookup::Unknown
        ) {
            let family = runtime_family_name(&key);
            let entry = unknown.entry(family).or_insert_with(|| (0, key.clone()));
            entry.0 += 1;
        }
    }
    unknown
}

fn table_rows(db: &Connection, table: &str) -> i64 {
    read_storage_usage(db)
        .unwrap()
        .tables
        .into_iter()
        .find(|entry| entry.name == table)
        .map_or(0, |entry| entry.rows)
}

fn seed_high_count_workload(hub: &Path, now: i64) -> Vec<String> {
    {
        let store = Store::open(hub).unwrap();
        store.create_account("a").unwrap();
        store.put_runtime("a", "desired", b"connected").unwrap();
        store
            .stage_sync("a", "blocked-chatroom-del", b"blocked-payload", b"c0")
            .unwrap();
        store.block_sync("a", "blocked-chatroom-del").unwrap();
        store
            .put_runtime("a", "apply-origin:blocked-chatroom-del", b"live")
            .unwrap();
        store
            .put_runtime("a", "projected:blocked-chatroom-del:0", b"1")
            .unwrap();
        store.close().unwrap();
    }

    let db_path = hub.join("accounts/a/agent/control.sqlite");
    let media_dir = hub.join("accounts/a/agent/media");
    std::fs::create_dir_all(&media_dir).unwrap();
    let mut sidecar_files = Vec::new();
    let stamp = chrono::DateTime::from_timestamp(now, 0)
        .unwrap()
        .to_rfc3339();

    let mut db = Connection::open(&db_path).unwrap();
    let tx = db.transaction().unwrap();
    seed_batches_and_runtime(&tx, &stamp);
    seed_media_and_jobs(&tx, &media_dir, &stamp, &mut sidecar_files);
    seed_operations_and_skipped(&tx, &stamp);
    tx.commit().unwrap();
    sidecar_files
}

fn seed_batches_and_runtime(tx: &rusqlite::Transaction<'_>, stamp: &str) {
    let mut ins_ai = tx
        .prepare(
            "INSERT INTO apply_intents(id,payload,state,created_at,stream) \
             VALUES(?1,?2,'projected',?3,'message')",
        )
        .unwrap();
    let mut ins_rt = tx
        .prepare("INSERT OR REPLACE INTO runtime(key,value) VALUES(?1,?2)")
        .unwrap();
    for i in 0..320usize {
        let batch = format!("batch-{i:04}");
        ins_ai
            .execute(params![batch, vec![b'p'; 256], stamp])
            .unwrap();
        ins_rt
            .execute(params![format!("apply-origin:{batch}"), b"live".as_slice()])
            .unwrap();
        ins_rt
            .execute(params![format!("projected:{batch}:0"), b"1".as_slice()])
            .unwrap();
        ins_rt
            .execute(params![
                format!("projected:{batch}:0:message-started"),
                b"1".as_slice()
            ])
            .unwrap();
        ins_rt
            .execute(params![
                format!("event:message:msg_{i:04}"),
                b"1".as_slice()
            ])
            .unwrap();
        ins_rt
            .execute(params![
                format!("contact-notifications:projected:{batch}:0:peer_{}", i % 10),
                b"1".as_slice()
            ])
            .unwrap();
    }
    // Unregistered runtime key families added since #726/#731.
    for i in 0..8usize {
        for key in [
            format!("event:thread-fold:op-{i:04}:1"),
            format!("event:openim-contact:projected:batch-{i:04}:0"),
            format!("event:thread-openim:projected:batch-{i:04}:1"),
            format!("openim-flag-change:projected:batch-{i:04}:2"),
        ] {
            ins_rt.execute(params![key, b"1".as_slice()]).unwrap();
        }
    }
}

fn seed_media_and_jobs(
    tx: &rusqlite::Transaction<'_>,
    media_dir: &Path,
    stamp: &str,
    sidecar_files: &mut Vec<String>,
) {
    let mut ins_ma = tx
        .prepare(
            "INSERT INTO media_assets(\
                id,message_id,variant,kind,metadata_json,plan,payload,\
                updated_at,payload_file,profile_key\
             ) VALUES(?1,?2,?3,?4,?5,?6,NULL,?7,?8,?9)",
        )
        .unwrap();
    let mut ins_mj = tx
        .prepare(
            "INSERT INTO media_jobs(\
                id,idempotency_key,request_hash,kind,state,phase,attempts,\
                cancel_requested,retryable,error_code,data_json,payload,\
                created_at,updated_at\
             ) VALUES(?1,?2,?3,'download',?4,'completed',1,0,0,NULL,?5,x'',?6,?6)",
        )
        .unwrap();
    let mut ins_rt = tx
        .prepare("INSERT OR REPLACE INTO runtime(key,value) VALUES(?1,?2)")
        .unwrap();
    let hash = "0".repeat(64);
    let small_plan = vec![b'p'; 512];
    for i in 0..120usize {
        let id = format!("asset_{i:040x}");
        let msg = format!("msg_{i:040x}");
        let (kind, variant, state, profile_key, job_state) = match i % 4 {
            0 => (
                "image",
                "original",
                "available",
                Some("message"),
                "available",
            ),
            1 => ("voice", "normal", "available", Some("message"), "available"),
            2 => ("image", "thumbnail", "pending", None, "available"),
            _ => ("image", "standard", "failed", None, "failed"),
        };
        let meta = format!(
            r#"{{"id":"{id}","accountId":"a","messageId":"{msg}","kind":"{kind}","variant":"{variant}","state":"{state}","officialWriteback":"complete","byteLength":4096}}"#
        );
        ins_ma
            .execute(params![
                id,
                msg,
                variant,
                kind,
                meta,
                small_plan,
                stamp,
                Option::<&str>::None,
                profile_key
            ])
            .unwrap();
        let job_id = format!("job_{i:032x}");
        let key = format!("download:{id}");
        let data = format!(r#"{{"assetId":"{id}","completedBytes":4096}}"#);
        ins_mj
            .execute(params![job_id, key, hash, job_state, data, stamp])
            .unwrap();
        ins_rt
            .execute(params![format!("job-event:{job_id}"), b"100".as_slice()])
            .unwrap();
    }
    // 40 sidecar-only cached stickers with private payload files on disk.
    for i in 0..40usize {
        let id = format!("asset_sidecar_{i:032x}");
        let msg = format!("msg_sidecar_{i:032x}");
        let file_name = format!("{i:032x}.bin");
        std::fs::write(media_dir.join(&file_name), vec![b's'; 2048]).unwrap();
        sidecar_files.push(file_name.clone());
        let meta = format!(
            r#"{{"id":"{id}","accountId":"a","messageId":"{msg}","kind":"sticker","variant":"original","state":"available","officialWriteback":"unsupported","byteLength":2048}}"#
        );
        ins_ma
            .execute(params![
                id,
                msg,
                "original",
                "sticker",
                meta,
                small_plan,
                stamp,
                file_name,
                Option::<&str>::None
            ])
            .unwrap();
    }
}

fn seed_operations_and_skipped(tx: &rusqlite::Transaction<'_>, stamp: &str) {
    let mut ins_op = tx
        .prepare(
            "INSERT INTO operations(id,kind,state,result_json,created_at,updated_at) \
             VALUES(?1,'metadata','succeeded','{}',?2,?2)",
        )
        .unwrap();
    for i in 0..80usize {
        ins_op
            .execute(params![format!("op_meta_{i:04}"), stamp])
            .unwrap();
    }
    let mut ins_rt = tx
        .prepare("INSERT OR REPLACE INTO runtime(key,value) VALUES(?1,?2)")
        .unwrap();
    // 50 status_notification op 2 + 30 unknown_native_command skipped controls
    // (exceeds the 32-per-form cap immediately).
    for i in 0..80usize {
        let receipt = format!("projected:batch-{i:04}:0");
        let label = if i < 50 {
            r#"{"commandId":5,"messageType":51,"classification":"status_notification","operationIds":[2],"peerKind":"ordinary","reason":"unsupported_sync_control"}"#
        } else {
            r#"{"commandId":9999,"messageType":null,"classification":"unknown_native_command","operationIds":[],"reason":"unsupported_sync_control"}"#
        };
        ins_rt
            .execute(params![
                format!("skipped-control:{receipt}"),
                label.as_bytes()
            ])
            .unwrap();
        ins_rt
            .execute(params![format!("sync-control:{receipt}"), vec![b'c'; 512]])
            .unwrap();
    }
}

fn check_stage_findings(
    db: &Connection,
    media_dir: &Path,
    stage: &str,
    days: i64,
    findings: &mut Vec<String>,
) {
    for (family, (rows, sample)) in unknown_runtime_families(db) {
        findings.push(format!(
            "{stage} runtime family '{family}': {rows} unregistered rows (sample={sample}) — writer: {}",
            writer_for_family(&family)
        ));
    }
    let families = runtime_family_counts(db);
    let usage = read_storage_usage(db).unwrap();
    for form in &usage.skipped_controls {
        if form.commands > SKIPPED_CONTROL_PER_FORM {
            findings.push(format!(
                "{stage} runtime family 'skipped-control': form (cmd={:?}, type={:?}, ops={:?}) has {} rows > per-form bound {SKIPPED_CONTROL_PER_FORM} — writer: {}",
                form.command_id, form.message_type, form.operation_ids, form.commands,
                writer_for_family("skipped-control"),
            ));
        }
    }
    if days >= 2 {
        for family in [
            "apply-origin",
            "contact-notifications",
            "openim-flag-change",
        ] {
            let expected = if family == "apply-origin" { 1 } else { 0 };
            let rows = families.get(family).copied().unwrap_or(0);
            if rows > expected {
                findings.push(format!(
                    "{stage} runtime family '{family}': {rows} rows > bound {expected} — writer: {}",
                    writer_for_family(family),
                ));
            }
        }
    }
    if days >= 9 {
        let jobs: i64 = db
            .query_row(
                "SELECT count(*) FROM media_jobs WHERE kind='download'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if jobs > 0 {
            findings.push(format!(
                "{stage} table 'media_jobs' (download): {jobs} rows > bound 0 — writer: crates/wechat-core/src/media.rs (start_media_transfer_owned)"
            ));
        }
        let recreatable: i64 = db
            .query_row(
                "SELECT count(*) FROM media_assets WHERE profile_key IS NOT NULL OR (payload IS NULL AND payload_file IS NULL)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if recreatable > 0 {
            findings.push(format!(
                "{stage} table 'media_assets' (profile-backed/byte-less): {recreatable} rows > bound 0 — writer: crates/wechat-core/src/media_listing.rs (list_planned_asset)"
            ));
        }
        let intents = table_rows(db, "apply_intents");
        let intent_bound = RECENT_MESSAGE_BATCHES + 1;
        if intents > intent_bound {
            findings.push(format!(
                "{stage} table 'apply_intents': {intents} rows > bound {intent_bound} (256 recent + 1 blocked) — writer: crates/wechat-store/src/operations.rs (stage_sync_if_new)"
            ));
        }
        let meta_ops: i64 = db
            .query_row(
                "SELECT count(*) FROM operations WHERE kind='metadata'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if meta_ops > 0 {
            findings.push(format!(
                "{stage} table 'operations' (metadata): {meta_ops} rows > bound 0 — writer: crates/wechat-store/src/operations.rs (create_operation)"
            ));
        }
        let projected = families.get("projected").copied().unwrap_or(0);
        if projected > 1 {
            findings.push(format!(
                "{stage} runtime family 'projected': {projected} rows > bound 1 (blocked batch) — writer: {}",
                writer_for_family("projected"),
            ));
        }
        let job_events = families.get("job-event").copied().unwrap_or(0);
        if job_events > 0 {
            findings.push(format!(
                "{stage} runtime family 'job-event': {job_events} rows > bound 0 — writer: {}",
                writer_for_family("job-event"),
            ));
        }
        let retired_media: i64 = db
            .query_row(
                "SELECT count(*) FROM retired_keys WHERE family IN ('media-job','media-job-key','media-asset')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if retired_media > 0 {
            findings.push(format!(
                "{stage} table 'retired_keys' (media): {retired_media} rows > bound 0 — writer: crates/wechat-store/src/retention_steps.rs"
            ));
        }
    }
    if days >= 35 {
        let skipped = families.get("skipped-control").copied().unwrap_or(0);
        if skipped > 0 {
            findings.push(format!(
                "{stage} runtime family 'skipped-control': {skipped} rows > bound 0 — writer: {}",
                writer_for_family("skipped-control"),
            ));
        }
        let sync_ctrl = families.get("sync-control").copied().unwrap_or(0);
        if sync_ctrl > 0 {
            findings.push(format!(
                "{stage} runtime family 'sync-control': {sync_ctrl} rows > bound 0 — writer: {}",
                writer_for_family("sync-control"),
            ));
        }
        let assets = table_rows(db, "media_assets");
        if assets > 0 {
            findings.push(format!(
                "{stage} table 'media_assets' (sidecar-only past 30d): {assets} rows > bound 0 — writer: crates/wechat-core/src/media_listing.rs"
            ));
        }
        let remaining_files = std::fs::read_dir(media_dir)
            .unwrap()
            .filter_map(Result::ok)
            .count();
        if remaining_files > 0 {
            findings.push(format!(
                "{stage} agent/media/: {remaining_files} payload files > bound 0 after sidecar eviction — writer: crates/wechat-store/src/retention_steps.rs"
            ));
        }
    }
}

#[test]
fn retention_bounds_all_tables_and_runtime_families_after_high_count_workload() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    let now = unix_seconds();
    let _sidecar_files = seed_high_count_workload(&hub, now);
    let db_path = hub.join("accounts/a/agent/control.sqlite");
    let media_dir = hub.join("accounts/a/agent/media");

    let mut findings = Vec::new();
    for days in [0_i64, 2, 9, 35] {
        {
            let store = Store::open_existing(&hub).unwrap();
            let _ = run_retention_to_completion(&store, "a", now + days * DAY);
            store.close().unwrap();
        }
        let db = Connection::open(&db_path).unwrap();
        let stage = format!("[+{days}d]");
        check_stage_findings(&db, &media_dir, &stage, days, &mut findings);
        // Recovery safety: the blocked batch and its 2 runtime receipts always survive.
        let blocked: i64 = db
            .query_row(
                "SELECT count(*) FROM apply_intents WHERE id='blocked-chatroom-del' AND state='blocked' AND length(payload)>0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(blocked, 1, "{stage} blocked batch must survive retention");
        let audit = audit_runtime(&db).unwrap();
        assert_eq!(audit.oversized_rows, 0, "{stage} oversized runtime keys");
    }
    assert!(
        findings.is_empty(),
        "sidecar retention bounds exceeded:\n  {}",
        findings.join("\n  ")
    );
}

#[test]
fn sidecar_only_media_and_skipped_control_count_caps_apply_immediately_on_day_zero() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    let now = unix_seconds();
    {
        let store = Store::open(&hub).unwrap();
        store.create_account("a").unwrap();
        store.put_runtime("a", "desired", b"connected").unwrap();
        store.close().unwrap();
    }
    let db_path = hub.join("accounts/a/agent/control.sqlite");
    let media_dir = hub.join("accounts/a/agent/media");
    std::fs::create_dir_all(&media_dir).unwrap();
    {
        let mut db = Connection::open(&db_path).unwrap();
        let tx = db.transaction().unwrap();
        let mut ins_ma = tx
            .prepare(
                "INSERT INTO media_assets(\
                    id,message_id,variant,kind,metadata_json,plan,payload,\
                    updated_at,payload_file,profile_key\
                 ) VALUES(?1,?2,'original','sticker',?3,?4,NULL,?5,?6,NULL)",
            )
            .unwrap();
        for i in 0..1_050usize {
            let id = format!("asset_cap_{i:032x}");
            let msg = format!("msg_cap_{i:032x}");
            let file_name = format!("{i:032x}.bin");
            std::fs::write(media_dir.join(&file_name), b"sticker").unwrap();
            let ts = chrono::DateTime::from_timestamp(now - 2_000 + i as i64, 0)
                .unwrap()
                .to_rfc3339();
            let meta = format!(
                r#"{{"id":"{id}","accountId":"a","messageId":"{msg}","kind":"sticker","variant":"original","state":"available","officialWriteback":"unsupported","byteLength":7}}"#
            );
            ins_ma
                .execute(params![id, msg, meta, b"plan".as_slice(), ts, file_name])
                .unwrap();
        }
        drop(ins_ma);
        let mut ins_rt = tx
            .prepare("INSERT INTO runtime(key,value) VALUES(?1,?2)")
            .unwrap();
        for i in 0..600usize {
            let receipt = format!("projected:cap-{i:04}:0");
            let label = format!(
                r#"{{"commandId":{},"messageType":null,"classification":"unknown_native_command","operationIds":[],"reason":"unsupported_sync_control"}}"#,
                1000 + (i % 30)
            );
            ins_rt
                .execute(params![
                    format!("skipped-control:{receipt}"),
                    label.as_bytes()
                ])
                .unwrap();
            ins_rt
                .execute(params![
                    format!("sync-control:{receipt}"),
                    b"raw-bytes".as_slice()
                ])
                .unwrap();
        }
        drop(ins_rt);
        tx.commit().unwrap();
    }

    {
        let store = Store::open_existing(&hub).unwrap();
        let _ = run_retention_to_completion(&store, "a", now);
        store.close().unwrap();
    }

    let db = Connection::open(&db_path).unwrap();
    let mut findings = Vec::new();
    let remaining_assets = table_rows(&db, "media_assets");
    if remaining_assets > SIDECAR_MEDIA_MAX_COUNT {
        findings.push(format!(
            "[+0d] table 'media_assets' (sidecar-only count cap): {remaining_assets} rows > bound {SIDECAR_MEDIA_MAX_COUNT} — writer: crates/wechat-core/src/media_listing.rs"
        ));
    }
    let remaining_files = std::fs::read_dir(&media_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect::<BTreeSet<_>>();
    if remaining_files.len() as i64 > SIDECAR_MEDIA_MAX_COUNT {
        findings.push(format!(
            "[+0d] agent/media/ (sidecar-only files): {} files > bound {SIDECAR_MEDIA_MAX_COUNT} — writer: crates/wechat-store/src/retention_steps.rs",
            remaining_files.len()
        ));
    }
    let skipped = runtime_family_counts(&db)
        .get("skipped-control")
        .copied()
        .unwrap_or(0);
    if skipped > SKIPPED_CONTROL_TOTAL {
        findings.push(format!(
            "[+0d] runtime family 'skipped-control' (total cap): {skipped} rows > bound {SKIPPED_CONTROL_TOTAL} — writer: {}",
            writer_for_family("skipped-control"),
        ));
    }
    assert!(
        findings.is_empty(),
        "Day-0 count caps exceeded:\n  {}",
        findings.join("\n  ")
    );
}

#[test]
fn sidecar_media_byte_cap_lru_and_redownload_after_eviction() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    let now = unix_seconds();
    {
        let store = Store::open(&hub).unwrap();
        store.create_account("a").unwrap();
        store.put_runtime("a", "desired", b"connected").unwrap();
        store.close().unwrap();
    }
    let db_path = hub.join("accounts/a/agent/control.sqlite");
    let media_dir = hub.join("accounts/a/agent/media");
    std::fs::create_dir_all(&media_dir).unwrap();
    // 5 stickers × 32 MiB = 160 MiB (> 128 MiB cap): oldest 1 must evict,
    // leaving 4 (128 MiB), and its finished download job must go with it so
    // re-downloading starts fresh.
    {
        let mut db = Connection::open(&db_path).unwrap();
        let tx = db.transaction().unwrap();
        let hash = "0".repeat(64);
        for i in 0..5usize {
            let id = format!("asset_lru_{i:032x}");
            let msg = format!("msg_lru_{i:032x}");
            let file_name = format!("0000000000000000000000000000000{i}.bin");
            std::fs::write(media_dir.join(&file_name), b"payload").unwrap();
            let ts = chrono::DateTime::from_timestamp(now - 500 + (i as i64) * 60, 0)
                .unwrap()
                .to_rfc3339();
            let meta = format!(
                r#"{{"id":"{id}","accountId":"a","messageId":"{msg}","kind":"sticker","variant":"original","state":"available","officialWriteback":"unsupported","byteLength":{}}}"#,
                32 * 1024 * 1024
            );
            tx.execute(
                "INSERT INTO media_assets(id,message_id,variant,kind,metadata_json,plan,payload,updated_at,payload_file,profile_key) \
                 VALUES(?1,?2,'original','sticker',?3,?4,NULL,?5,?6,NULL)",
                params![id, msg, meta, b"plan".as_slice(), ts, file_name],
            )
            .unwrap();
            let job_id = format!("job_lru_{i:032x}");
            tx.execute(
                "INSERT INTO media_jobs(id,idempotency_key,request_hash,kind,state,phase,attempts,cancel_requested,retryable,error_code,data_json,payload,created_at,updated_at) \
                 VALUES(?1,?2,?3,'download','available','completed',1,0,0,NULL,?4,x'',?5,?5)",
                params![job_id, format!("download:{id}"), hash, format!(r#"{{"assetId":"{id}"}}"#), ts],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    let store = Store::open_existing(&hub).unwrap();
    let _ = run_retention_to_completion(&store, "a", now);
    let evicted = format!("asset_lru_{:032x}", 0usize);
    assert!(
        store.media_asset("a", &evicted).is_err(),
        "oldest sticker should evict"
    );
    assert!(
        !media_dir
            .join("00000000000000000000000000000000.bin")
            .exists(),
        "evicted payload file should be unlinked"
    );
    for i in 1..5usize {
        let kept = format!("asset_lru_{i:032x}");
        assert!(
            store.media_asset("a", &kept).is_ok(),
            "{kept} should remain"
        );
    }
    // Re-downloading the evicted asset creates a fresh queued job (not the stale finished one).
    let (fresh, created) = store
        .create_media_job(
            "a",
            "job_redownload",
            &format!("download:{evicted}"),
            &"0".repeat(64),
            "download",
            &serde_json::json!({"assetId": evicted}),
            b"",
        )
        .unwrap();
    assert!(created);
    assert_eq!(fresh.state, "queued");
}

#[test]
fn favorite_skipped_is_bounded_by_count_and_age() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    let now = unix_seconds();
    {
        let store = Store::open(&hub).unwrap();
        store.create_account("a").unwrap();
        for i in 0..600usize {
            let key = format!("favorite-skipped:{i:064x}");
            store.put_runtime("a", &key, b"raw-fav").unwrap();
        }
        let _ = run_retention_to_completion(&store, "a", now);
        store.close().unwrap();
    }
    let db_path = hub.join("accounts/a/agent/control.sqlite");
    {
        let db = Connection::open(&db_path).unwrap();
        let left = runtime_family_counts(&db)
            .get("favorite-skipped")
            .copied()
            .unwrap_or(0);
        assert_eq!(left, SKIPPED_CONTROL_TOTAL);
    }
    {
        let store = Store::open_existing(&hub).unwrap();
        let _ = run_retention_to_completion(&store, "a", now + 35 * DAY);
        store.close().unwrap();
    }
    let db = Connection::open(&db_path).unwrap();
    let aged = runtime_family_counts(&db)
        .get("favorite-skipped")
        .copied()
        .unwrap_or(0);
    assert_eq!(aged, 0);
}

#[test]
fn new_control_store_uses_incremental_auto_vacuum() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    {
        let store = Store::open(&hub).unwrap();
        store.create_account("a").unwrap();
        store.put_runtime("a", "desired", b"connected").unwrap();
        store.close().unwrap();
    }
    let db = Connection::open(hub.join("accounts/a/agent/control.sqlite")).unwrap();
    let mode: i64 = db
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(
        mode, 2,
        "new control.sqlite should enable auto_vacuum=INCREMENTAL"
    );
}

#[test]
fn download_renewal_chain_keeps_predecessor_until_tail_ages_out_and_keeps_sent_stickers() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    let now = unix_seconds();
    let old_ts = chrono::DateTime::from_timestamp(now - 10 * DAY, 0)
        .unwrap()
        .to_rfc3339();
    let fresh_ts = chrono::DateTime::from_timestamp(now - DAY, 0)
        .unwrap()
        .to_rfc3339();
    {
        let store = Store::open(&hub).unwrap();
        store.create_account("a").unwrap();
        store.put_runtime("a", "desired", b"connected").unwrap();
        store.close().unwrap();
    }
    let db_path = hub.join("accounts/a/agent/control.sqlite");
    {
        let db = Connection::open(&db_path).unwrap();
        // Renewal chain: job1 failed 10d ago, job2 succeeded 1d ago pointing after job1.
        db.execute(
            "INSERT INTO media_jobs(id,idempotency_key,request_hash,kind,state,phase,attempts,cancel_requested,retryable,error_code,data_json,payload,created_at,updated_at) \
             VALUES('job1','download:asset_chain','h1','download','failed','failed',1,0,0,'timeout','{\"assetId\":\"asset_chain\"}',x'',?1,?1)",
            params![old_ts],
        )
        .unwrap();
        db.execute(
            "INSERT INTO media_jobs(id,idempotency_key,request_hash,kind,state,phase,attempts,cancel_requested,retryable,error_code,data_json,payload,created_at,updated_at) \
             VALUES('job2','download:asset_chain:after:job1','h2','download','cancelled','cancelled',1,0,0,'cancelled','{\"assetId\":\"asset_chain\"}',x'',?1,?1)",
            params![fresh_ts],
        )
        .unwrap();
        // Sent sticker asset with profile_key='sticker-message:...' must never be pruned.
        db.execute(
            "INSERT INTO media_assets(\
                id,message_id,variant,kind,metadata_json,plan,payload,\
                updated_at,payload_file,profile_key\
             ) VALUES(\
                'asset_sticker_sent','msg_s','original','sticker',\
                '{\"id\":\"asset_sticker_sent\",\"state\":\"available\",\"officialWriteback\":\"complete\"}',\
                x'01',NULL,?1,NULL,'sticker-message:2026-12:deadbeef'\
             )",
            params![old_ts],
        )
        .unwrap();
    }
    // At `now`, job2 is only 1d old so job1 MUST stay to preserve the renewal chain head.
    {
        let store = Store::open_existing(&hub).unwrap();
        let _ = run_retention_to_completion(&store, "a", now);
        store.close().unwrap();
    }
    {
        let db = Connection::open(&db_path).unwrap();
        let jobs: i64 = db
            .query_row("SELECT count(*) FROM media_jobs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            jobs, 2,
            "renewal chain predecessor must stay while tail is fresh"
        );
        let stickers: i64 = db
            .query_row(
                "SELECT count(*) FROM media_assets WHERE id='asset_sticker_sent'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            stickers, 1,
            "sent sticker asset must never be pruned by retention"
        );
    }
    // After 10 more days, job2 ages out first, and then job1 ages out cleanly too.
    {
        let store = Store::open_existing(&hub).unwrap();
        let _ = run_retention_to_completion(&store, "a", now + 10 * DAY);
        let _ = run_retention_to_completion(&store, "a", now + 10 * DAY);
        store.close().unwrap();
    }
    let db = Connection::open(&db_path).unwrap();
    let jobs: i64 = db
        .query_row("SELECT count(*) FROM media_jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        jobs, 0,
        "entire renewal chain should prune cleanly once tail ages out"
    );
    let stickers: i64 = db
        .query_row(
            "SELECT count(*) FROM media_assets WHERE id='asset_sticker_sent'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        stickers, 1,
        "sent sticker asset must remain even after 20 days"
    );
}

#[test]
fn retryable_failed_download_jobs_age_out_after_thirty_days_with_their_assets() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    let now = unix_seconds();
    {
        let store = Store::open(&hub).unwrap();
        store.create_account("a").unwrap();
        store.put_runtime("a", "desired", b"connected").unwrap();
        store.close().unwrap();
    }
    let db_path = hub.join("accounts/a/agent/control.sqlite");
    let ts = chrono::DateTime::from_timestamp(now, 0)
        .unwrap()
        .to_rfc3339();
    {
        let db = Connection::open(&db_path).unwrap();
        db.execute(
            "INSERT INTO media_assets(\
                id,message_id,variant,kind,metadata_json,plan,payload,\
                updated_at,payload_file,profile_key\
             ) VALUES(\
                'asset_retry_fail','msg_rf','original','image',\
                '{\"id\":\"asset_retry_fail\",\"state\":\"failed\",\"retryable\":true}',\
                x'01',NULL,?1,NULL,NULL\
             )",
            params![ts],
        )
        .unwrap();
        db.execute(
            "INSERT INTO media_jobs(\
                id,idempotency_key,request_hash,kind,state,phase,attempts,\
                cancel_requested,retryable,error_code,data_json,payload,created_at,updated_at\
             ) VALUES(\
                'dl_retry_fail','download:asset_retry_fail','h1','download',\
                'failed','downloading',1,0,1,'transport_unavailable',\
                '{\"assetId\":\"asset_retry_fail\"}',x'',?1,?1\
             )",
            params![ts],
        )
        .unwrap();
        db.execute(
            "INSERT INTO runtime(key,value) VALUES('job-event:dl_retry_fail',x'01')",
            [],
        )
        .unwrap();
    }
    // After 10 days (> 7d IDLE_ASSET_DAYS, < 30d RECEIPT_DAYS), retryable failed
    // download and its asset both stay so manual retry remains possible.
    {
        let store = Store::open_existing(&hub).unwrap();
        let _ = run_retention_to_completion(&store, "a", now + 10 * DAY);
        store.close().unwrap();
    }
    {
        let db = Connection::open(&db_path).unwrap();
        assert_eq!(table_rows(&db, "media_jobs"), 1);
        assert_eq!(table_rows(&db, "media_assets"), 1);
    }
    // After 31 days (> 30d RECEIPT_DAYS), the retryable download job, its
    // job-event note, and its orphaned asset all prune cleanly without retiring.
    {
        let store = Store::open_existing(&hub).unwrap();
        let _ = run_retention_to_completion(&store, "a", now + 31 * DAY);
        let _ = run_retention_to_completion(&store, "a", now + 31 * DAY);
        store.close().unwrap();
    }
    let db = Connection::open(&db_path).unwrap();
    assert_eq!(table_rows(&db, "media_jobs"), 0);
    assert_eq!(table_rows(&db, "media_assets"), 0);
    assert_eq!(table_rows(&db, "retired_keys"), 0);
    let job_event: i64 = db
        .query_row(
            "SELECT count(*) FROM runtime WHERE key='job-event:dl_retry_fail'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(job_event, 0);
}

fn run_store_preview(
    db_path: &Path,
    account: &str,
    now: i64,
) -> Option<wechat_store::AccountTrimReport> {
    let preview = wechat_store::PreviewAccountStore::open(db_path, account).unwrap()?;
    let before = preview.store().all_storage_usage(account).unwrap();
    let (_, steps, _) = preview
        .store()
        .trim_account_retention(account, now)
        .unwrap();
    let media_dir = db_path.parent().unwrap().join("media");
    let media_files_removed = preview
        .store()
        .count_sweepable_media_files_in(account, &media_dir)
        .unwrap();
    let after = preview.store().all_storage_usage(account).unwrap();
    Some(
        preview
            .finish_preview(
                account,
                &before,
                &after,
                wechat_store::TrimOutcome {
                    steps,
                    vacuumed: false,
                    vacuum_skipped_reason: None,
                    media_files_removed,
                    vault_warning: None,
                    media_warning: None,
                },
            )
            .unwrap(),
    )
}

#[test]
fn preview_store_matches_retention_trim_without_touching_source() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    let now = unix_seconds();
    let _files = seed_high_count_workload(&hub, now);
    let db_path = hub.join("accounts/a/agent/control.sqlite");
    // Simulate a pre-4.4.1 store with auto_vacuum=NONE so trim proves it
    // upgrades the store to INCREMENTAL during VACUUM.
    {
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch("PRAGMA auto_vacuum=NONE; VACUUM;")
            .unwrap();
    }

    let before_bytes = std::fs::read(&db_path).unwrap();
    let preview = run_store_preview(&db_path, "a", now + 35 * DAY)
        .expect("seeded store must produce a trim preview");
    assert_eq!(
        before_bytes,
        std::fs::read(&db_path).unwrap(),
        "PreviewAccountStore must not modify control.sqlite"
    );
    assert!(!preview.vacuumed);
    assert!(preview.total_rows_removed > 0);
    assert!(preview.reclaimed_bytes > 0);

    let applied = {
        let store = Store::open_existing(&hub).unwrap();
        let before = store.all_storage_usage("a").unwrap();
        let media_before = store.count_media_files("a").unwrap();
        let _ = store.sweep_media_files("a").unwrap();
        let (_, steps, _) = store.trim_account_retention("a", now + 35 * DAY).unwrap();
        let _ = store.sweep_media_files("a").unwrap();
        let media_after = store.count_media_files("a").unwrap();
        let (vacuumed, vacuum_skipped_reason) = store.vacuum_control_or_note("a").unwrap();
        let after = store.all_storage_usage("a").unwrap();
        store.close().unwrap();
        wechat_store::AccountTrimReport::from_diff(
            "a",
            &before,
            &after,
            wechat_store::TrimOutcome {
                steps,
                vacuumed,
                vacuum_skipped_reason,
                media_files_removed: media_before.saturating_sub(media_after),
                vault_warning: None,
                media_warning: None,
            },
        )
    };
    assert!(applied.vacuumed);
    assert_eq!(applied.free_bytes_after, 0);
    assert_eq!(applied.total_rows_removed, preview.total_rows_removed);
    assert_eq!(applied.media_files_removed, preview.media_files_removed);
    assert_eq!(applied.tables, preview.tables);
    assert_eq!(applied.runtime_families, preview.runtime_families);
    let db = Connection::open(&db_path).unwrap();
    let auto_vacuum: i64 = db
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(auto_vacuum, 2, "VACUUM should upgrade store to INCREMENTAL");
}

#[test]
fn preview_handles_clean_db_compaction_only_and_uncheckpointed_wal() {
    let temp = tempfile::tempdir().unwrap();
    let hub = temp.path().join("hub");
    let now = unix_seconds();
    {
        let store = Store::open(&hub).unwrap();
        store.create_account("a").unwrap();
        store.put_runtime("a", "desired", b"connected").unwrap();
        store.close().unwrap();
    }
    let db_path = hub.join("accounts/a/agent/control.sqlite");

    // 1. Clean DB with no retention-day marker yet: preview must not claim
    //    file_bytes_after > file_bytes_before when mark_day adds today's marker.
    let clean = run_store_preview(&db_path, "a", now).unwrap();
    assert_eq!(clean.total_rows_removed, 0);
    assert_eq!(clean.reclaimed_bytes, 0);
    assert_eq!(clean.file_bytes_after, clean.file_bytes_before);

    // 2. Compaction-only case (`rows_removed == 0`, `bytes_removed > 0`) written
    //    into an uncheckpointed `-wal` (`wal_autocheckpoint=0`), snapshotted
    //    before close so the stopped DB retains the uncheckpointed `-wal`/`-shm`.
    let two_days_ago = chrono::DateTime::from_timestamp(now - 2 * DAY, 0)
        .unwrap()
        .to_rfc3339();
    let wal_path = db_path.with_file_name("control.sqlite-wal");
    let shm_path = db_path.with_file_name("control.sqlite-shm");
    let (main_snap, wal_snap, shm_snap) = {
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        let big = vec![b'B'; 65_536];
        for i in 0..8usize {
            db.execute(
                "INSERT INTO outbox(id,idempotency_key,payload_hash,destination,payload,state,client_id,server_id,error_code,created_at) \
                 VALUES(?1,?2,'h','peer',?3,'failed','c',NULL,'err',?4)",
                params![
                    format!("ob_{i}"),
                    format!("ok_{i}"),
                    big.as_slice(),
                    two_days_ago
                ],
            )
            .unwrap();
        }
        (
            std::fs::read(&db_path).unwrap(),
            std::fs::read(&wal_path).unwrap(),
            std::fs::read(&shm_path).unwrap(),
        )
    };
    for (path, bytes) in [
        (&db_path, &main_snap),
        (&wal_path, &wal_snap),
        (&shm_path, &shm_snap),
    ] {
        let mut f = wechat_platform::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        std::io::Write::write_all(&mut f, bytes).unwrap();
    }
    assert!(
        std::fs::metadata(&wal_path).is_ok_and(|m| m.len() > 0),
        "test fixture should have an uncheckpointed -wal"
    );
    let wal_before = std::fs::read(&wal_path).unwrap();
    let compact_preview = run_store_preview(&db_path, "a", now).unwrap();
    assert_eq!(
        wal_before,
        std::fs::read(&wal_path).unwrap(),
        "preview must leave uncheckpointed -wal byte-for-byte untouched"
    );
    assert_eq!(compact_preview.total_rows_removed, 0);
    assert!(
        compact_preview
            .tables
            .iter()
            .any(|t| t.name == "outbox" && t.rows_removed == 0 && t.bytes_removed >= 500_000),
        "compaction-only outbox byte reduction must appear in preview: {:?}",
        compact_preview.tables
    );
    assert!(
        compact_preview.reclaimed_bytes >= 400_000,
        "compaction-only preview must report reclaimed bytes via exact VACUUM: {compact_preview:?}"
    );
}
