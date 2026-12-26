use super::*;
use serde_json::json;

fn write_private(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        wechat_platform::private_dir(parent).unwrap();
    }
    let mut f = wechat_platform::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    std::io::Write::write_all(&mut f, bytes).unwrap();
}

fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, (u64, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, (u64, Vec<u8>)>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let rel = path.strip_prefix(base).unwrap().to_path_buf();
                if let Ok(meta) = fs::symlink_metadata(&path) {
                    if meta.is_dir() {
                        walk(base, &path, out);
                    } else if meta.is_file() {
                        let bytes = fs::read(&path).unwrap_or_default();
                        out.insert(rel, (meta.len(), bytes));
                    }
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Seed a stopped account `control.sqlite` using only `wechat_store::Store`
/// APIs: aged `runtime` rows before an old `retention-day:` marker, >512
/// `skipped-control:`/`sync-control:` pairs, >1,000 sidecar-only media assets
/// with payload files, one blocked sync batch + receipt (must survive), a
/// `.sqlite-recovery-20261201` backup folder (must stay), and an official
/// profile placeholder file (must stay).
fn seed_trim_fixture(data_dir: &Path, account: &str) {
    wechat_platform::private_dir(data_dir).unwrap();
    let blob = vec![b'x'; 2_048];
    {
        let store = Store::open(data_dir).unwrap();
        store.create_account(account).unwrap();
        store.put_runtime(account, "desired", b"connected").unwrap();

        // 1. Old runtime rows written before the old retention-day marker.
        for i in 0..400usize {
            store
                .put_runtime(account, &format!("projected:old-{i:04}:0"), &blob)
                .unwrap();
            store
                .put_runtime(
                    account,
                    &format!("sync-control:projected:old-{i:04}:0"),
                    &blob,
                )
                .unwrap();
        }
        // 600 skipped-control + sync-control pairs (exceeds 512 total cap & 32/form cap).
        let label = br#"{"commandId":5,"messageType":51,"classification":"status_notification","operationIds":[2],"reason":"unsupported_sync_control"}"#;
        for i in 0..600usize {
            let receipt = format!("projected:skip-{i:04}:0");
            store
                .put_runtime(account, &format!("skipped-control:{receipt}"), label)
                .unwrap();
            store
                .put_runtime(account, &format!("sync-control:{receipt}"), &blob)
                .unwrap();
        }
        // Day marker 35 days ago (within MARK_DAYS=400, older than RECEIPT_DAYS=30)
        // sits AFTER all old runtime rows above.
        let old_day =
            chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() - 35 * 86_400, 0)
                .unwrap()
                .format("%Y-%m-%d");
        store
            .put_runtime(account, &format!("retention-day:{old_day}"), b"1")
            .unwrap();

        // 2. Blocked batch + its runtime receipt (MUST survive both preview and --fix).
        store
            .stage_sync(account, "blocked-keep", &blob, b"cur")
            .unwrap();
        store.block_sync(account, "blocked-keep").unwrap();
        store
            .put_runtime(account, "projected:blocked-keep:0", b"1")
            .unwrap();

        // 3. 1,020 sidecar-only cached stickers (exceeds 1,000-row cap -> 20 evicted).
        for i in 0..1_020usize {
            let id = format!("asset_sc_{i:04}");
            let msg = format!("msg_sc_{i:04}");
            let meta = json!({
                "id": id,
                "accountId": account,
                "messageId": msg,
                "kind": "sticker",
                "variant": "original",
                "state": "available",
                "officialWriteback": "unsupported",
                "byteLength": 64
            });
            store
                .put_media_asset(
                    account,
                    &wechat_store::MediaAssetRecord {
                        id: id.clone(),
                        message_id: Some(msg),
                        variant: "original".into(),
                        kind: "sticker".into(),
                        metadata: meta.clone(),
                        plan: vec![1, 2, 3, 4],
                        payload: None,
                    },
                )
                .unwrap();
            store
                .save_media_asset(account, &id, &meta, Some(&[b's'; 64]))
                .unwrap();
        }
        store.close().unwrap();
    }

    let agent_dir = data_dir.join("accounts").join(account).join("agent");
    // Recovery backup & official profile files that `--fix` must NEVER delete.
    write_private(
        &agent_dir.join(".sqlite-recovery-20261201/control.sqlite"),
        b"backup-kept",
    );
    write_private(
        &data_dir
            .join("accounts")
            .join(account)
            .join("profile/db_storage/message/message_0.db"),
        b"profile-kept",
    );
}

#[tokio::test]
async fn plain_doctor_previews_trim_readonly_and_fix_applies_and_vacuums() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    seed_trim_fixture(&data_dir, "acct1");

    let env = Environment {
        home: Some(temp.path().to_path_buf()),
        ..Default::default()
    };
    let overrides = Overrides {
        data_dir: Some(data_dir.clone()),
        listen: Some("127.0.0.1:19991".parse().unwrap()),
        ..Default::default()
    };

    // 1. Plain `wx daemon doctor` must stay byte-for-byte read-only while
    //    reporting exact trimmable rows per table & runtime family.
    let before_tree = snapshot_tree(&data_dir);
    let preview_report = diagnose(
        &overrides,
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        before_tree,
        snapshot_tree(&data_dir),
        "plain `wx daemon doctor` must leave the stopped data folder byte-for-byte unchanged"
    );
    assert_eq!(preview_report.store_trims.len(), 1);
    let preview = &preview_report.store_trims[0];
    assert_eq!(preview.mode, TrimMode::Preview);
    assert!(!preview.report.vacuumed);
    assert!(preview.report.total_rows_removed >= 2_000);
    assert!(preview.report.reclaimed_bytes > 1024 * 1024);
    assert_eq!(preview.report.media_files_removed, 20);
    assert!(preview
        .report
        .tables
        .iter()
        .any(|t| t.name == "runtime" && t.rows_removed >= 1_900));
    assert!(preview
        .report
        .tables
        .iter()
        .any(|t| t.name == "media_assets" && t.rows_removed == 20));
    assert!(preview
        .report
        .runtime_families
        .iter()
        .any(|f| f.name == "projected" && f.rows_removed == 400));
    assert!(preview
        .report
        .runtime_families
        .iter()
        .any(|f| f.name == "skipped-control" && f.rows_removed == 600));

    let preview_check = preview_report
        .checks
        .iter()
        .find(|c| c.id == "account.acct1.trim")
        .unwrap();
    assert_eq!(preview_check.status, CheckStatus::Warn);
    assert!(preview_check.next.as_deref().unwrap().contains("--fix"));

    let human_preview = format_human(&preview_report);
    assert!(human_preview.contains("Store trim preview for account acct1"));
    assert!(human_preview.contains("Runtime family"));
    assert!(human_preview.contains("skipped-control"));

    // 2. `wx daemon doctor --fix` while stopped trims everything, runs VACUUM,
    //    preserves blocked batches, `.sqlite-recovery-*` backups, and official profiles.
    let fix_report = diagnose(
        &overrides,
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(fix_report.store_trims.len(), 1);
    let applied = &fix_report.store_trims[0];
    assert_eq!(applied.mode, TrimMode::Applied);
    assert!(applied.report.vacuumed);
    assert_eq!(applied.report.free_bytes_after, 0);
    assert!(applied.report.file_bytes_after < applied.report.file_bytes_before / 2);
    assert_eq!(
        applied.report.total_rows_removed,
        preview.report.total_rows_removed
    );
    assert_eq!(applied.report.media_files_removed, 20);

    let fix_check = fix_report
        .checks
        .iter()
        .find(|c| c.id == "account.acct1.trim")
        .unwrap();
    assert_eq!(fix_check.status, CheckStatus::Ok);
    assert!(fix_check.message.contains("VACUUM complete"));

    let human_fix = format_human(&fix_report);
    assert!(human_fix.contains("stopped (--fix)"));
    assert!(human_fix.contains("Store trim applied for account acct1"));

    // Verify recovery safety, media cleanup, and preserved files.
    let agent_dir = data_dir.join("accounts/acct1/agent");
    assert!(agent_dir
        .join(".sqlite-recovery-20261201/control.sqlite")
        .is_file());
    assert!(data_dir
        .join("accounts/acct1/profile/db_storage/message/message_0.db")
        .is_file());
    assert_eq!(
        fs::read_dir(agent_dir.join("media"))
            .unwrap()
            .filter_map(Result::ok)
            .count(),
        1_000
    );

    {
        let store = Store::open_existing(&data_dir).unwrap();
        assert_eq!(
            store.blocked_sync_count("acct1").unwrap(),
            1,
            "blocked batch must survive --fix"
        );
        assert_eq!(
            store
                .runtime("acct1", "projected:blocked-keep:0")
                .unwrap()
                .as_deref(),
            Some(b"1".as_slice()),
            "blocked batch receipt must survive --fix"
        );
        store.close().unwrap();
    }

    // 3. Running `--fix` a second time is idempotent and `owner.lock` was released.
    let second = diagnose(
        &overrides,
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(second.store_trims.len(), 1);
    assert_eq!(second.store_trims[0].report.total_rows_removed, 0);
}

#[tokio::test]
async fn doctor_fix_refuses_when_daemon_is_running_or_owner_lock_is_held() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    seed_trim_fixture(&data_dir, "acct1");

    let env = Environment {
        home: Some(temp.path().to_path_buf()),
        ..Default::default()
    };
    let overrides = Overrides {
        data_dir: Some(data_dir.clone()),
        listen: Some("127.0.0.1:19992".parse().unwrap()),
        ..Default::default()
    };

    // Case A: Another process holds `owner.lock`.
    let live_store = Store::open_existing(&data_dir).unwrap();
    let report = diagnose(
        &overrides,
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: true,
        },
    )
    .await
    .unwrap();
    let trim_fail = report
        .checks
        .iter()
        .find(|c| c.id == "store.trim")
        .expect("expected store.trim failure when owner.lock is held");
    assert_eq!(trim_fail.status, CheckStatus::Fail);
    assert!(trim_fail.message.contains("owner.lock"));
    assert!(report.store_trims.is_empty());
    drop(live_store);

    // Case B: `daemon/process.json` records a live PID (this test process).
    let pid = std::process::id();
    let (start_ticks, executable) = wechat_platform::process_identity(pid).unwrap();
    write_private(
        &data_dir.join("daemon/process.json"),
        serde_json::to_vec(&json!({
            "pid": pid,
            "startTicks": start_ticks,
            "executable": executable,
            "dataDir": data_dir,
            "endpoint": "http://127.0.0.1:19992",
            "serverId": "srv-live",
            "ownershipGeneration": "gen-live"
        }))
        .unwrap()
        .as_slice(),
    );

    let report_live = diagnose(
        &overrides,
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: true,
        },
    )
    .await
    .unwrap();
    let running_fail = report_live
        .checks
        .iter()
        .find(|c| c.id == "store.trim")
        .expect("expected store.trim failure when daemon is running");
    assert_eq!(running_fail.status, CheckStatus::Fail);
    assert!(running_fail.message.contains("while"));
    assert!(running_fail.message.contains("is running"));
    assert!(report_live.store_trims.is_empty());
}

#[tokio::test]
async fn doctor_fix_trims_healthy_account_and_skips_damaged_account_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    seed_trim_fixture(&data_dir, "good");
    {
        let store = Store::open_existing(&data_dir).unwrap();
        store.create_account("damaged").unwrap();
        store.close().unwrap();
    }
    let bad_dir = data_dir.join("accounts/damaged/agent");
    write_private(&bad_dir.join("control.sqlite-shm"), &[0xde, 0xad, 0xbe]);
    write_private(&bad_dir.join("control.sqlite-wal"), &[]);
    let bad_before = snapshot_tree(&bad_dir);

    let env = Environment {
        home: Some(temp.path().to_path_buf()),
        ..Default::default()
    };
    let overrides = Overrides {
        data_dir: Some(data_dir.clone()),
        listen: Some("127.0.0.1:19993".parse().unwrap()),
        ..Default::default()
    };

    let report = diagnose(
        &overrides,
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: true,
        },
    )
    .await
    .unwrap();

    assert_eq!(report.store_trims.len(), 1);
    assert_eq!(report.store_trims[0].report.account_id, "good");
    assert!(report.store_trims[0].report.vacuumed);

    let bad_check = report
        .checks
        .iter()
        .find(|c| c.id == "account.damaged.trim")
        .unwrap();
    assert_eq!(bad_check.status, CheckStatus::Warn);
    assert!(bad_check.message.contains("Skipped trimming"));
    assert_eq!(
        bad_before,
        snapshot_tree(&bad_dir),
        "damaged account files must remain byte-for-byte untouched"
    );
}

#[tokio::test]
async fn doctor_fix_with_storage_key_keeps_recall_evidence_and_leaves_siblings_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    seed_trim_fixture(&data_dir, "good");

    // Create real vault keys (`storage-key` and `cursor-key`) as a real daemon does,
    // plus recall evidence on `good`, a `retain_recovery: true` sibling (`recovery`,
    // 3-byte zero `-shm`), and an admission-refused sibling (`corrupt`).
    write_private(&data_dir.join("storage-key"), &[7u8; 32]);
    write_private(&data_dir.join("cursor-key"), &[9u8; 32]);
    {
        let store = Store::open_existing(&data_dir).unwrap();
        // Recall evidence written before the old retention-day marker must survive.
        store
            .put_runtime(
                "good",
                "sync-control:projected:recall-batch:0",
                b"raw-recall",
            )
            .unwrap();
        store
            .put_runtime(
                "good",
                "recall-control:msg-recall-1",
                b"projected:recall-batch:0",
            )
            .unwrap();
        let old_day =
            chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() - 34 * 86_400, 0)
                .unwrap()
                .format("%Y-%m-%d");
        store
            .put_runtime("good", &format!("retention-day:{old_day}"), b"1")
            .unwrap();
        store.create_account("recovery").unwrap();
        store.create_account("corrupt").unwrap();
        store.close().unwrap();
    }

    let recovery_dir = data_dir.join("accounts/recovery/agent");
    write_private(&recovery_dir.join("control.sqlite-shm"), &[0, 0, 0]);
    write_private(&recovery_dir.join("control.sqlite-wal"), &[]);
    let recovery_before = snapshot_tree(&recovery_dir);

    let corrupt_dir = data_dir.join("accounts/corrupt/agent");
    write_private(&corrupt_dir.join("control.sqlite-shm"), &[0xde, 0xad, 0xbe]);
    write_private(&corrupt_dir.join("control.sqlite-wal"), &[]);
    let corrupt_before = snapshot_tree(&corrupt_dir);

    let env = Environment {
        home: Some(temp.path().to_path_buf()),
        ..Default::default()
    };
    let overrides = Overrides {
        data_dir: Some(data_dir.clone()),
        listen: Some("127.0.0.1:19994".parse().unwrap()),
        ..Default::default()
    };

    let report = diagnose(
        &overrides,
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: true,
        },
    )
    .await
    .unwrap();

    assert_eq!(report.store_trims.len(), 1);
    assert_eq!(report.store_trims[0].report.account_id, "good");
    assert!(report.store_trims[0].report.vacuumed);

    // Neither the `retain_recovery` sibling nor the `corrupt` sibling may be
    // opened, recovered, or have `.sqlite-admission-*`/`.sqlite-recovery-*` created.
    assert_eq!(
        recovery_before,
        snapshot_tree(&recovery_dir),
        "retain_recovery sibling must remain byte-for-byte untouched by --fix"
    );
    assert_eq!(
        corrupt_before,
        snapshot_tree(&corrupt_dir),
        "corrupt sibling must remain byte-for-byte untouched by --fix"
    );

    // Recall evidence on `good` must survive `--fix`.
    let store = Store::open_existing(&data_dir).unwrap();
    assert_eq!(
        store
            .runtime("good", "sync-control:projected:recall-batch:0")
            .unwrap()
            .as_deref(),
        Some(b"raw-recall".as_slice()),
        "recall sync-control evidence must survive --fix"
    );
    assert_eq!(
        store
            .runtime("good", "recall-control:msg-recall-1")
            .unwrap()
            .as_deref(),
        Some(b"projected:recall-batch:0".as_slice()),
        "recall-control pointer must survive --fix"
    );
    store.close().unwrap();
}

#[tokio::test]
async fn doctor_fix_refuses_invalid_config_symlink_data_dir_and_reports_fix_state() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    seed_trim_fixture(&data_dir, "acct1");
    let stale_proc = data_dir.join("daemon/process.json");
    write_private(
        &stale_proc,
        serde_json::to_vec(&json!({
            "pid": u32::MAX,
            "startTicks": "1",
            "executable": "/nonexistent/wx",
            "dataDir": data_dir,
            "endpoint": "http://127.0.0.1:19995",
            "serverId": "srv-old",
            "ownershipGeneration": "gen-old"
        }))
        .unwrap()
        .as_slice(),
    );

    // 1. Invalid `server/config.toml` must prevent BOTH process.json removal and store trim.
    let bad_cfg = temp.path().join("cfg/bad-server.toml");
    write_private(&bad_cfg, b"schemaVersion = 999\n");
    let before = snapshot_tree(&data_dir);
    let env = Environment {
        home: Some(temp.path().to_path_buf()),
        ..Default::default()
    };
    let bad_cfg_report = diagnose(
        &Overrides {
            data_dir: Some(data_dir.clone()),
            server_config: Some(bad_cfg),
            listen: Some("127.0.0.1:19995".parse().unwrap()),
            ..Default::default()
        },
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: true,
        },
    )
    .await
    .unwrap();
    assert!(bad_cfg_report
        .checks
        .iter()
        .any(|c| c.id == "store.trim" && c.status == CheckStatus::Fail));
    assert!(
        stale_proc.is_file(),
        "stale process.json must stay when server config is invalid"
    );
    assert_eq!(before, snapshot_tree(&data_dir));

    // 2. Symlink `data_dir` must be refused without mutating the target folder.
    #[cfg(unix)]
    {
        let link_dir = temp.path().join("data-link");
        std::os::unix::fs::symlink(&data_dir, &link_dir).unwrap();
        let sym_report = diagnose(
            &Overrides {
                data_dir: Some(link_dir),
                listen: Some("127.0.0.1:19995".parse().unwrap()),
                ..Default::default()
            },
            &env,
            temp.path(),
            &DoctorOptions {
                all: false,
                fix: true,
            },
        )
        .await
        .unwrap();
        assert!(sym_report
            .checks
            .iter()
            .any(|c| c.id == "store.trim" && c.status == CheckStatus::Fail));
        assert_eq!(before, snapshot_tree(&data_dir));
    }

    // 3. Running daemon + stale process.json: check_process_record receives fix=false
    //    when daemon_running=true, so process.json must stay untouched.
    let mut proc_checks = Vec::new();
    let rec = doctor_discovery::read_process_record(&data_dir);
    check_process_record(&data_dir, &rec, true, Some(12345), false, &mut proc_checks);
    assert!(
        stale_proc.is_file(),
        "stale process.json must not be removed while daemon is running"
    );

    // 4. Stopped 0-account folder with `--fix` must print `stopped (--fix)`,
    //    never `stopped (read-only check)`.
    let empty_dir = temp.path().join("empty-data");
    wechat_platform::private_dir(&empty_dir).unwrap();
    let empty_report = diagnose(
        &Overrides {
            data_dir: Some(empty_dir),
            listen: Some("127.0.0.1:19996".parse().unwrap()),
            ..Default::default()
        },
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: true,
        },
    )
    .await
    .unwrap();
    let human = format_human(&empty_report);
    assert!(human.contains("stopped (--fix)"), "got:\n{human}");
    assert!(
        !human.contains("stopped (read-only check)"),
        "got:\n{human}"
    );
}

#[tokio::test]
async fn doctor_preview_matches_fix_with_sticker_prep_orphans_and_skips_unregistered() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    wechat_platform::private_dir(&data_dir).unwrap();
    write_private(&data_dir.join("storage-key"), &[11u8; 32]);
    let now = chrono::Utc::now().timestamp();
    {
        let store = Store::open(&data_dir).unwrap();
        store.create_account("acct1").unwrap();
        store.put_runtime("acct1", "desired", b"connected").unwrap();
        let prep_meta = json!({
            "id": "sticker_prep_expired",
            "accountId": "acct1",
            "kind": "sticker",
            "variant": "original",
            "state": "available",
            "jobId": "prep_job_1",
            "preparationExpiresAt": now - 3600
        });
        store
            .put_media_asset(
                "acct1",
                &wechat_store::MediaAssetRecord {
                    id: "sticker_prep_expired".into(),
                    message_id: None,
                    variant: "original".into(),
                    kind: "sticker".into(),
                    metadata: prep_meta.clone(),
                    plan: vec![],
                    payload: None,
                },
            )
            .unwrap();
        store
            .save_media_asset(
                "acct1",
                "sticker_prep_expired",
                &prep_meta,
                Some(&[b'p'; 64]),
            )
            .unwrap();
        store.close().unwrap();
    }

    let media_dir = data_dir.join("accounts/acct1/agent/media");
    write_private(
        &media_dir.join(format!("{}.bin", "a".repeat(32))),
        b"orphan",
    );
    write_private(&media_dir.join(".tmp-crash"), b"partial");

    // Add an unregistered account folder (valid control.sqlite, not in registry.sqlite).
    let unreg_db = data_dir.join("accounts/unreg/agent/control.sqlite");
    let acct1_db_bytes = fs::read(data_dir.join("accounts/acct1/agent/control.sqlite")).unwrap();
    write_private(&unreg_db, &acct1_db_bytes);
    let unreg_before = snapshot_tree(&data_dir.join("accounts/unreg"));

    let env = Environment {
        home: Some(temp.path().to_path_buf()),
        ..Default::default()
    };
    let overrides = Overrides {
        data_dir: Some(data_dir.clone()),
        listen: Some("127.0.0.1:19997".parse().unwrap()),
        ..Default::default()
    };

    // 1. Plain doctor preview must skip unregistered `unreg`, stay read-only,
    //    and count all 3 removable media files (expired sticker prep + orphan + tmp).
    let tree_before = snapshot_tree(&data_dir);
    let preview_report = diagnose(
        &overrides,
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(tree_before, snapshot_tree(&data_dir));
    assert_eq!(preview_report.store_trims.len(), 1);
    let preview = &preview_report.store_trims[0];
    assert_eq!(preview.report.account_id, "acct1");
    assert!(preview.report.vault_warning.is_none());
    assert_eq!(preview.report.media_files_removed, 3);
    assert!(
        !preview_report
            .checks
            .iter()
            .any(|c| c.id == "account.unreg.trim"),
        "preview must skip unregistered account folders"
    );

    // 2. `--fix` must match preview counts exactly and skip `unreg` untouched.
    let fix_report = diagnose(
        &overrides,
        &env,
        temp.path(),
        &DoctorOptions {
            all: false,
            fix: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(fix_report.store_trims.len(), 1);
    let applied = &fix_report.store_trims[0];
    assert_eq!(applied.report.account_id, "acct1");
    assert!(applied.report.vault_warning.is_none());
    assert_eq!(
        applied.report.total_rows_removed,
        preview.report.total_rows_removed
    );
    assert_eq!(
        applied.report.media_files_removed,
        preview.report.media_files_removed
    );
    assert_eq!(applied.report.tables, preview.report.tables);
    assert_eq!(
        applied.report.runtime_families,
        preview.report.runtime_families
    );
    assert_eq!(
        unreg_before,
        snapshot_tree(&data_dir.join("accounts/unreg"))
    );
}

#[tokio::test]
async fn doctor_warns_when_storage_key_cannot_be_opened() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    wechat_platform::private_dir(&data_dir).unwrap();
    {
        let store = Store::open(&data_dir).unwrap();
        store.create_account("acct1").unwrap();
        store.put_runtime("acct1", "desired", b"connected").unwrap();
        store.close().unwrap();
    }
    write_private(&data_dir.join("storage-key"), b"short");

    let env = Environment {
        home: Some(temp.path().to_path_buf()),
        ..Default::default()
    };
    let overrides = Overrides {
        data_dir: Some(data_dir),
        listen: Some("127.0.0.1:19998".parse().unwrap()),
        ..Default::default()
    };

    for fix in [false, true] {
        let report = diagnose(
            &overrides,
            &env,
            temp.path(),
            &DoctorOptions { all: false, fix },
        )
        .await
        .unwrap();
        assert!(report.store_trims[0].report.vault_warning.is_some());
        let check = report
            .checks
            .iter()
            .find(|c| c.id == "account.acct1.trim")
            .unwrap();
        assert_eq!(check.status, CheckStatus::Warn);
        assert!(format_human(&report).contains("Warning:"));
    }
}

#[tokio::test]
async fn doctor_all_reads_each_folders_own_allow_unsafe_protocol_and_refuses_bad_config() {
    let temp = tempfile::tempdir().unwrap();
    let other_dir = temp.path().join("other-data");
    wechat_platform::private_dir(&other_dir).unwrap();
    {
        let store = Store::open(&other_dir).unwrap();
        store.create_account("acct1").unwrap();
        let vault = wechat_store::vault::Vault::open(&other_dir.join("storage-key"), true).unwrap();
        for i in 0..45u64 {
            let digest = format!("{i:064x}");
            let payload = format!("pending-{i}");
            store
                .enqueue_unsafe_push(
                    "acct1",
                    &digest,
                    |seq, id| wechat_store::UnsafePushStoredMeta {
                        id,
                        seq,
                        source: "sync_control".into(),
                        stream: "message".into(),
                        command_id: Some(901),
                        message_type: None,
                        app_message_type: None,
                        classification: Some("unknown_native_command".into()),
                        reason: Some("unsupported_sync_control".into()),
                        system_kind: None,
                        peer_kind: None,
                        operation_ids: vec![],
                        message_id: None,
                        received_at: chrono::Utc::now().timestamp(),
                        payload_bytes: payload.len(),
                        acknowledged_at: None,
                        outcome: None,
                    },
                    |raw_key| vault.seal("acct1", raw_key, payload.as_bytes()),
                )
                .unwrap();
        }
        store.close().unwrap();
    }

    let good_cfg = temp.path().join("cfg/other-server.toml");
    write_private(
        &good_cfg,
        b"schemaVersion = 1\nallowUnsafeProtocol = true\n",
    );
    let env = Environment {
        home: Some(temp.path().to_path_buf()),
        ..Default::default()
    };
    let discovered = doctor_discovery::DiscoveredDaemon {
        owner: DaemonOwner::WxDaemon,
        address: "http://127.0.0.1:19991".into(),
        listen: Some("127.0.0.1:19991".parse().unwrap()),
        data_dir: other_dir.clone(),
        state: "stopped".into(),
        pid: None,
        server_config: Some(good_cfg),
        token_file: None,
    };

    // 1. Valid per-folder config with allowUnsafeProtocol = true must preserve all 45 pending pushes.
    let (resolved_cfg, cfg_err) =
        resolve_other_folder_config(&discovered, &other_dir, &env, temp.path());
    assert!(cfg_err.is_none());
    assert!(resolved_cfg.allow_unsafe_protocol);

    let mut checks = Vec::new();
    let mut trims = Vec::new();
    let ids: BTreeSet<String> = ["acct1".to_owned()].into_iter().collect();
    run_folder_trim(
        &other_dir,
        true,
        true,
        true,
        &resolved_cfg,
        false,
        None,
        None,
        true,
        true,
        &ids,
        &ids,
        &ids,
        &mut checks,
        &mut trims,
    );
    let store_after = Store::open(&other_dir).unwrap();
    assert_eq!(store_after.unsafe_push_counts("acct1").unwrap(), (45, 0));
    store_after.close().unwrap();
    drop(store_after);

    // 2. Malformed per-folder config must report a config error and refuse offline trimming.
    let bad_cfg = temp.path().join("cfg/other-bad.toml");
    write_private(&bad_cfg, b"schemaVersion = 999\n");
    let bad_discovered = doctor_discovery::DiscoveredDaemon {
        server_config: Some(bad_cfg),
        ..discovered
    };
    let (bad_resolved, bad_err) =
        resolve_other_folder_config(&bad_discovered, &other_dir, &env, temp.path());
    assert!(bad_err.is_some());
    let mut bad_checks = Vec::new();
    let mut bad_trims = Vec::new();
    run_folder_trim(
        &other_dir,
        true,
        false,
        true,
        &bad_resolved,
        false,
        None,
        None,
        true,
        true,
        &ids,
        &ids,
        &ids,
        &mut bad_checks,
        &mut bad_trims,
    );
    assert!(bad_checks
        .iter()
        .any(|c| c.id == "store.trim" && c.status == CheckStatus::Fail));
    let store_still = Store::open(&other_dir).unwrap();
    assert_eq!(store_still.unsafe_push_counts("acct1").unwrap(), (45, 0));
    store_still.close().unwrap();
}

#[tokio::test]
async fn doctor_all_discovery_preserves_malformed_default_config_and_refuses_trim() {
    let temp = tempfile::tempdir().unwrap();
    // End-to-end discovery via `diagnose(..., all: true, fix: true)`: when the
    // default folder's `server/config.toml` exists and is malformed, discovery
    // must preserve its path so `--all --fix` refuses to trim that default folder.
    let home_dir = temp.path().join("home-discovery");
    let default_data = home_dir.join(".local/share/agent-wechat");
    let default_cfg = home_dir.join(".config/agent-wechat/server/config.toml");
    let target_data = temp.path().join("target-other");
    let target_cfg = temp.path().join("cfg/target-server.toml");
    wechat_platform::private_dir(&default_data).unwrap();
    wechat_platform::private_dir(&target_data).unwrap();
    write_private(&default_cfg, b"schemaVersion = 999\n");
    write_private(&target_cfg, b"schemaVersion = 1\n");
    {
        let store = Store::open(&default_data).unwrap();
        store.create_account("acct_def").unwrap();
        let vault =
            wechat_store::vault::Vault::open(&default_data.join("storage-key"), true).unwrap();
        for i in 0..45u64 {
            let digest = format!("{i:064x}");
            let payload = format!("def-pending-{i}");
            store
                .enqueue_unsafe_push(
                    "acct_def",
                    &digest,
                    |seq, id| wechat_store::UnsafePushStoredMeta {
                        id,
                        seq,
                        source: "sync_control".into(),
                        stream: "message".into(),
                        command_id: Some(902),
                        message_type: None,
                        app_message_type: None,
                        classification: Some("unknown_native_command".into()),
                        reason: Some("unsupported_sync_control".into()),
                        system_kind: None,
                        peer_kind: None,
                        operation_ids: vec![],
                        message_id: None,
                        received_at: chrono::Utc::now().timestamp(),
                        payload_bytes: payload.len(),
                        acknowledged_at: None,
                        outcome: None,
                    },
                    |raw_key| vault.seal("acct_def", raw_key, payload.as_bytes()),
                )
                .unwrap();
        }
        store.close().unwrap();
    }
    let disc_env = Environment {
        home: Some(home_dir.clone()),
        config_home: Some(home_dir.join(".config")),
        data_home: Some(home_dir.join(".local/share")),
        ..Default::default()
    };
    let report = diagnose(
        &Overrides {
            data_dir: Some(target_data),
            server_config: Some(target_cfg),
            listen: Some("127.0.0.1:19992".parse().unwrap()),
            ..Default::default()
        },
        &disc_env,
        temp.path(),
        &DoctorOptions {
            all: true,
            fix: true,
        },
    )
    .await
    .unwrap();
    let other_entry = report
        .others
        .iter()
        .find(|entry| entry.data_dir == default_data)
        .expect("default folder should be discovered");
    assert!(other_entry
        .checks
        .as_ref()
        .unwrap()
        .iter()
        .any(|c| c.id == "store.trim" && c.status == CheckStatus::Fail));
    let default_after = Store::open(&default_data).unwrap();
    assert_eq!(
        default_after.unsafe_push_counts("acct_def").unwrap(),
        (45, 0)
    );
    default_after.close().unwrap();
}
