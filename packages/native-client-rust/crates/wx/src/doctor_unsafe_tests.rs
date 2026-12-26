use super::*;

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
    let expected_default = doctor_discovery::canonical_or_original(&default_data);
    let other_entry = report
        .others
        .iter()
        .find(|entry| doctor_discovery::canonical_or_original(&entry.data_dir) == expected_default)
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

fn seed_pending_pushes(data_dir: &Path, account_id: &str, count: u64) {
    wechat_platform::private_dir(data_dir).unwrap();
    let store = Store::open(data_dir).unwrap();
    store.create_account(account_id).unwrap();
    let vault = wechat_store::vault::Vault::open(&data_dir.join("storage-key"), true).unwrap();
    for i in 0..count {
        let digest = format!("{i:064x}");
        let payload = format!("systemd-pending-{i}");
        store
            .enqueue_unsafe_push(
                account_id,
                &digest,
                |seq, id| wechat_store::UnsafePushStoredMeta {
                    id,
                    seq,
                    source: "sync_control".into(),
                    stream: "message".into(),
                    command_id: Some(903),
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
                |raw_key| vault.seal(account_id, raw_key, payload.as_bytes()),
            )
            .unwrap();
    }
    store.close().unwrap();
}

#[tokio::test]
async fn doctor_all_discovery_uses_systemd_unit_custom_config_for_default_folder() {
    let temp = tempfile::tempdir().unwrap();
    let home_dir = temp.path().join("home-systemd-default");
    let default_data = home_dir.join(".local/share/agent-wechat");
    let custom_cfg = home_dir.join("custom-server.toml");
    let target_data = temp.path().join("target-other");
    let target_cfg = temp.path().join("cfg/target-server.toml");
    let unit_path = home_dir.join(".config/systemd/user/agent-wechat-native.service");
    seed_pending_pushes(&default_data, "acct_sd_def", 45);
    wechat_platform::private_dir(&target_data).unwrap();
    write_private(
        &custom_cfg,
        b"schemaVersion = 1\nallowUnsafeProtocol = true\n",
    );
    write_private(&target_cfg, b"schemaVersion = 1\n");
    write_private(
        &unit_path,
        b"[Service]\nExecStart=/usr/bin/wx serve --server-config %h/custom-server.toml\n",
    );

    let disc_env = Environment {
        home: Some(home_dir.clone()),
        config_home: Some(home_dir.join(".config")),
        data_home: Some(home_dir.join(".local/share")),
        ..Default::default()
    };
    let report = diagnose(
        &Overrides {
            data_dir: Some(target_data.clone()),
            server_config: Some(target_cfg.clone()),
            listen: Some("127.0.0.1:19993".parse().unwrap()),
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
    let expected_default = doctor_discovery::canonical_or_original(&default_data);
    let other_entry = report
        .others
        .iter()
        .find(|entry| doctor_discovery::canonical_or_original(&entry.data_dir) == expected_default)
        .expect("default folder should be discovered");
    assert!(
        !other_entry
            .checks
            .as_ref()
            .unwrap()
            .iter()
            .any(|c| c.id == "store.trim" && c.status == CheckStatus::Fail),
        "valid custom systemd config should allow trim without error"
    );
    let after = Store::open(&default_data).unwrap();
    assert_eq!(after.unsafe_push_counts("acct_sd_def").unwrap(), (45, 0));
    after.close().unwrap();
    drop(after);

    // If that systemd unit's custom config is later missing or unparseable,
    // `--all --fix` must refuse trimming the default folder rather than falling back to off.
    std::fs::remove_file(&custom_cfg).unwrap();
    let missing_report = diagnose(
        &Overrides {
            data_dir: Some(target_data),
            server_config: Some(target_cfg),
            listen: Some("127.0.0.1:19993".parse().unwrap()),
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
    let expected_default = doctor_discovery::canonical_or_original(&default_data);
    let missing_entry = missing_report
        .others
        .iter()
        .find(|entry| doctor_discovery::canonical_or_original(&entry.data_dir) == expected_default)
        .expect("default folder should still be discovered");
    assert!(missing_entry
        .checks
        .as_ref()
        .unwrap()
        .iter()
        .any(|c| c.id == "store.trim" && c.status == CheckStatus::Fail));
    let after_missing = Store::open(&default_data).unwrap();
    assert_eq!(
        after_missing.unsafe_push_counts("acct_sd_def").unwrap(),
        (45, 0)
    );
    after_missing.close().unwrap();
}

#[tokio::test]
async fn doctor_all_discovery_refuses_trim_when_systemd_env_config_missing() {
    let temp = tempfile::tempdir().unwrap();
    let home_dir = temp.path().join("home-systemd-missing");
    let unit_data = home_dir.join("systemd-other-data");
    let target_data = temp.path().join("target-other");
    let target_cfg = temp.path().join("cfg/target-server.toml");
    let unit_path = home_dir.join(".config/systemd/user/agent-wechat-native.service");
    seed_pending_pushes(&unit_data, "acct_sd_miss", 45);
    wechat_platform::private_dir(&target_data).unwrap();
    write_private(&target_cfg, b"schemaVersion = 1\n");
    write_private(
        &unit_path,
        b"[Service]\nEnvironment=AGENT_WECHAT_SERVER_CONFIG=%h/missing-server.toml\nExecStart=/usr/bin/wx serve --data-dir %h/systemd-other-data\n",
    );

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
            listen: Some("127.0.0.1:19994".parse().unwrap()),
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
    let expected_unit = doctor_discovery::canonical_or_original(&unit_data);
    let other_entry = report
        .others
        .iter()
        .find(|entry| doctor_discovery::canonical_or_original(&entry.data_dir) == expected_unit)
        .expect("systemd data folder should be discovered");
    assert!(other_entry
        .checks
        .as_ref()
        .unwrap()
        .iter()
        .any(|c| c.id == "store.trim" && c.status == CheckStatus::Fail));
    let after = Store::open(&unit_data).unwrap();
    assert_eq!(after.unsafe_push_counts("acct_sd_miss").unwrap(), (45, 0));
    after.close().unwrap();
}
