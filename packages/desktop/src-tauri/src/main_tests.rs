use super::*;

fn fixture(directory: &std::path::Path, config: Config) -> Desktop {
    Desktop::new(
        None,
        config,
        directory.join("desktop.json"),
        directory.join("hub"),
        directory.to_owned(),
    )
}

fn remote_selected_with_local_saved() -> Config {
    let mut config = Config {
        active: Some("remote".into()),
        ..Config::default()
    };
    config.connections.push(hub::local_connection(&config));
    config.connections.push(Connection {
        id: "remote".into(),
        name: "Fixture remote".into(),
        endpoint: "https://hub.example".into(),
        local: false,
        server_id: None,
        certificate: None,
    });
    config
}

fn active_fixture(connection: Connection) -> Arc<Active> {
    Arc::new(Active {
        http: hub::http(&connection).unwrap(),
        connection,
        key: hub::fresh_key(),
        stream_cancel: CancellationToken::new(),
    })
}

#[cfg(unix)]
#[test]
fn unexpected_exit_classification_handles_official_clean_and_crash_states() {
    use std::os::unix::process::ExitStatusExt;
    let official_lock = classify_unexpected_exit(
        Some(std::process::ExitStatus::from_raw(1 << 8)),
        "error: database is locked\n",
        true,
    );
    assert_eq!(official_lock.state, "official_conflict");

    let official_clean =
        classify_unexpected_exit(Some(std::process::ExitStatus::from_raw(0)), "", true);
    assert_eq!(official_clean.state, "official_conflict");

    // An unrelated crash while official WeChat happens to be open keeps its crash reason.
    let unrelated_crash = classify_unexpected_exit(
        Some(std::process::ExitStatus::from_raw(libc::SIGKILL)),
        "panic: unexpected nil\n",
        true,
    );
    assert_eq!(unrelated_crash.state, "crashed");
    assert!(unrelated_crash
        .reason
        .as_deref()
        .unwrap()
        .contains("unexpected nil"));

    let clean = classify_unexpected_exit(
        Some(std::process::ExitStatus::from_raw(libc::SIGTERM)),
        "",
        false,
    );
    assert_eq!(clean.state, "stopped");

    let crashed = classify_unexpected_exit(
        Some(std::process::ExitStatus::from_raw(1 << 8)),
        "error: database check failed\n",
        false,
    );
    assert_eq!(crashed.state, "crashed");
    assert!(crashed
        .reason
        .as_deref()
        .unwrap()
        .contains("database check failed"));
}

#[tokio::test]
async fn delayed_exit_after_stop_intent_still_transitions_status() {
    let temporary = tempfile::tempdir().unwrap();
    let desktop = fixture(temporary.path(), Config::default());
    let (stop_intent_tx, _) = watch::channel(STOP_USER);
    let stop_intent = Arc::new(stop_intent_tx);
    let (_exited_tx, exited_rx) = watch::channel(false);
    {
        let mut inner = desktop.inner.lock().await;
        inner.hub_generation = 1;
        inner.local_status = LocalHubStatus::running();
        inner.hub = Some(RunningHub {
            generation: 1,
            pid: 42424,
            connection: hub::local_connection(&Config::default()),
            key: hub::fresh_key(),
            identity: serde_json::json!({"serverId": "fixture"}),
            stop_intent: stop_intent.clone(),
            exited: exited_rx,
        });
    }
    desktop.hub_pid.store(42424, Ordering::Release);
    #[cfg(unix)]
    let status = {
        use std::os::unix::process::ExitStatusExt;
        Ok(std::process::ExitStatus::from_raw(0))
    };
    #[cfg(not(unix))]
    let status = Err(std::io::Error::other("fixture"));
    desktop
        .handle_local_hub_exit(1, 42424, status, String::new(), stop_intent)
        .await;
    let inner = desktop.inner.lock().await;
    assert!(inner.hub.is_none());
    assert_eq!(inner.local_status.state, "stopped");
    assert_eq!(desktop.hub_pid.load(Ordering::Acquire), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn start_local_waits_for_stopping_hub_instead_of_returning_stale_identity() {
    use std::os::unix::fs::PermissionsExt;
    let temporary = tempfile::tempdir().unwrap();
    let marker = temporary.path().join("fresh-start");
    let executable = temporary.path().join("wx");
    std::fs::write(
        &executable,
        format!(
            "#!/bin/sh\ntouch '{}'\necho 'fresh start fixture' >&2\nexit 1\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let desktop = fixture(
        temporary.path(),
        Config {
            local_port: port,
            ..Config::default()
        },
    );

    let (stop_intent_tx, _) = watch::channel(STOP_IDLE);
    let stop_intent = Arc::new(stop_intent_tx);
    let (exited_tx, exited_rx) = watch::channel(false);
    {
        let mut inner = desktop.inner.lock().await;
        inner.hub_generation = 1;
        inner.local_status = LocalHubStatus::running();
        inner.hub = Some(RunningHub {
            generation: 1,
            pid: 42425,
            connection: hub::local_connection(&inner.config),
            key: hub::fresh_key(),
            identity: serde_json::json!({"serverId": "stale-stopping-hub"}),
            stop_intent: stop_intent.clone(),
            exited: exited_rx,
        });
    }

    let start_desktop = desktop.clone();
    let start_task = tokio::spawn(async move {
        start_desktop
            .start_local_unlocked(hub::fresh_key(), false)
            .await
    });

    // While the old hub is still shutting down, a fresh launch must not run yet.
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert!(
        !marker.exists(),
        "start_local_unlocked launched before stopping hub exited"
    );
    assert!(
        !start_task.is_finished(),
        "start_local_unlocked returned stale identity while hub was stopping"
    );

    // Complete the old hub's exit (mirroring the child exit watcher).
    {
        use std::os::unix::process::ExitStatusExt;
        desktop
            .handle_local_hub_exit(
                1,
                42425,
                Ok(std::process::ExitStatus::from_raw(0)),
                String::new(),
                stop_intent,
            )
            .await;
        let _ = exited_tx.send_replace(true);
    }

    // Now start_local_unlocked must loop and start a fresh process rather than returning stale identity.
    let err = start_task.await.unwrap().unwrap_err();
    assert!(
        marker.exists(),
        "fresh start did not run after old hub exited"
    );
    assert!(err.to_string().contains("fresh start fixture"));
}

#[tokio::test]
async fn start_local_wakes_immediately_when_aborted_stop_resets_intent() {
    let temporary = tempfile::tempdir().unwrap();
    let desktop = fixture(temporary.path(), Config::default());
    let (stop_intent_tx, _) = watch::channel(STOP_IDLE);
    let stop_intent = Arc::new(stop_intent_tx);
    let (_exited_tx, exited_rx) = watch::channel(false);
    {
        let mut inner = desktop.inner.lock().await;
        inner.hub_generation = 1;
        inner.local_status = LocalHubStatus::running();
        inner.hub = Some(RunningHub {
            generation: 1,
            pid: 42427,
            connection: hub::local_connection(&inner.config),
            key: hub::fresh_key(),
            identity: serde_json::json!({"serverId": "still-alive-hub"}),
            stop_intent: stop_intent.clone(),
            exited: exited_rx,
        });
    }

    let start_desktop = desktop.clone();
    let start_task = tokio::spawn(async move {
        start_desktop
            .start_local_unlocked(hub::fresh_key(), false)
            .await
    });

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!start_task.is_finished());

    // Calling off the stop (e.g. send_shutdown failed while hub stayed alive) wakes the waiter at once.
    let _ = stop_intent.send_replace(STOP_NONE);
    let identity = tokio::time::timeout(std::time::Duration::from_secs(2), start_task)
        .await
        .expect("start_local_unlocked hung after stop was called off")
        .unwrap()
        .unwrap();
    assert_eq!(identity["serverId"], "still-alive-hub");
}

#[tokio::test]
async fn stop_only_if_unused_skips_stop_when_local_is_wanted() {
    let temporary = tempfile::tempdir().unwrap();
    let mut config = remote_selected_with_local_saved();
    config.active = Some("local".into());
    let desktop = fixture(temporary.path(), config);
    let (stop_intent_tx, _) = watch::channel(STOP_NONE);
    let stop_intent = Arc::new(stop_intent_tx);
    let (_exited_tx, exited_rx) = watch::channel(false);
    {
        let mut inner = desktop.inner.lock().await;
        inner.hub_generation = 1;
        inner.local_status = LocalHubStatus::running();
        inner.hub = Some(RunningHub {
            generation: 1,
            pid: 42426,
            connection: hub::local_connection(&inner.config),
            key: hub::fresh_key(),
            identity: serde_json::json!({"serverId": "wanted-hub"}),
            stop_intent: stop_intent.clone(),
            exited: exited_rx,
        });
    }
    desktop
        .stop_local_unlocked(StopMode::OnlyIfUnused)
        .await
        .unwrap();
    assert_eq!(*stop_intent.borrow(), STOP_NONE);
    assert!(desktop.inner.lock().await.hub.is_some());
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_start_does_not_overwrite_stopped_status_on_bootstrap() {
    use std::os::unix::fs::PermissionsExt;
    let temporary = tempfile::tempdir().unwrap();
    let executable = temporary.path().join("wx");
    std::fs::write(&executable, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut config = remote_selected_with_local_saved();
    config.local_port = port;
    config.keep_local_hub_running = true;
    config.active = Some("remote".into());
    let desktop = fixture(temporary.path(), config);

    let bootstrap_desktop = desktop.clone();
    let bootstrap_task = tokio::spawn(async move {
        bootstrap_desktop
            .bootstrap_with_local_key(Some(hub::fresh_key()))
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while desktop.hub_pid.load(Ordering::Acquire) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("slow fixture child did not spawn");

    // User cancels startup during bootstrap -> status becomes `stopped` and must not be overwritten with `failed`.
    let mut done = {
        let mut inner = desktop.inner.lock().await;
        let done = {
            let starting = inner.starting.as_ref().expect("starting hub");
            starting.cancel.cancel();
            starting.done.clone()
        };
        inner.local_status = LocalHubStatus::stopped(
            "Local hub startup was cancelled. Start it again when you are ready.",
        );
        done
    };
    let _ = done.wait_for(|finished| *finished).await;
    // Remote activation fails in this fixture (no remote server/key), which must leave local_status untouched.
    let _ = bootstrap_task.await.unwrap();
    assert_eq!(desktop.inner.lock().await.local_status.state, "stopped");
}

#[tokio::test]
async fn local_retry_gate_fails_fast_when_not_running_and_never_starts_hub() {
    let temporary = tempfile::tempdir().unwrap();
    let desktop = fixture(temporary.path(), remote_selected_with_local_saved());

    // No selection / remote selection / quitting are rejected immediately.
    for (active, quit, expected) in [
        (None, 0, "Reconnect to the selected hub"),
        (
            Some(active_fixture(
                remote_selected_with_local_saved().connections.remove(1),
            )),
            0,
            "Reconnect to the selected hub",
        ),
        (
            Some(active_fixture(hub::local_connection(&Config::default()))),
            1,
            "The desktop app is shutting down",
        ),
    ] {
        desktop.inner.lock().await.active = active;
        desktop.quit.store(quit, Ordering::Release);
        let error = desktop.local_hub_ready_for_retry().await.unwrap_err();
        assert_eq!(error, expected);
    }

    // Stopped/crashed/starting local hub fails fast without launching a process.
    desktop.quit.store(0, Ordering::Release);
    desktop.inner.lock().await.active =
        Some(active_fixture(hub::local_connection(&Config::default())));
    desktop.inner.lock().await.local_status = LocalHubStatus::starting();
    assert!(desktop
        .local_hub_ready_for_retry()
        .await
        .unwrap_err()
        .contains("starting"));
    desktop.inner.lock().await.local_status = LocalHubStatus::crashed("crashed fixture");
    assert_eq!(
        desktop.local_hub_ready_for_retry().await.unwrap_err(),
        "crashed fixture"
    );
    assert!(!desktop.data.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn slow_local_start_keeps_inner_unlocked_and_cancels_on_quit() {
    use std::os::unix::fs::PermissionsExt;
    let temporary = tempfile::tempdir().unwrap();
    let executable = temporary.path().join("wx");
    std::fs::write(&executable, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let desktop = fixture(
        temporary.path(),
        Config {
            local_port: port,
            ..Config::default()
        },
    );

    let start_desktop = desktop.clone();
    let start_task = tokio::spawn(async move {
        start_desktop
            .start_local_unlocked(hub::fresh_key(), false)
            .await
    });

    // Wait until the slow child is actually spawned.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while desktop.hub_pid.load(Ordering::Acquire) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("slow fixture child did not spawn");

    // `inner` must be immediately acquirable while hub::start is waiting (Settings never freezes).
    let status = tokio::time::timeout(std::time::Duration::from_millis(250), async {
        desktop.inner.lock().await.local_status.clone()
    })
    .await
    .expect("inner lock was held across slow startup");
    assert_eq!(status.state, "starting");

    // Quit cancels the slow startup immediately and clears hub_pid.
    desktop.quit.store(1, Ordering::Release);
    tokio::time::timeout(std::time::Duration::from_secs(5), desktop.stop_hub())
        .await
        .expect("Quit hung waiting on slow local start")
        .unwrap();
    assert_eq!(desktop.hub_pid.load(Ordering::Acquire), 0);
    assert!(start_task.await.unwrap().is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn failed_local_start_records_stderr_and_does_not_loop() {
    use std::os::unix::fs::PermissionsExt;
    let temporary = tempfile::tempdir().unwrap();
    let executable = temporary.path().join("wx");
    std::fs::write(
        &executable,
        "#!/bin/sh\necho 'profile lock busy' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let desktop = fixture(
        temporary.path(),
        Config {
            local_port: port,
            ..Config::default()
        },
    );
    let err = desktop
        .start_local_unlocked(hub::fresh_key(), false)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("profile lock busy"));
    let inner = desktop.inner.lock().await;
    assert_eq!(inner.local_status.state, "failed");
    assert!(inner
        .local_status
        .reason
        .as_deref()
        .unwrap()
        .contains("profile lock busy"));
    assert!(inner.hub.is_none());
    assert_eq!(desktop.hub_pid.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn occupied_port_by_other_native_hub_is_classified_without_adopting() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let temporary = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut headers = String::new();
        loop {
            let n = reader.read_line(&mut headers).await.unwrap();
            if n <= 2 {
                break;
            }
        }
        assert!(
            !headers.to_ascii_lowercase().contains("authorization:"),
            "health probe must not send credentials"
        );
        let mut socket = reader.into_inner();
        let body = r#"{"ok":true}"#;
        let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        socket.write_all(resp.as_bytes()).await.unwrap();
    });
    let desktop = fixture(
        temporary.path(),
        Config {
            local_port: port,
            ..Config::default()
        },
    );
    let err = desktop
        .start_local_unlocked(hub::fresh_key(), false)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("wx daemon install"));
    let status = desktop.inner.lock().await.local_status.clone();
    assert_eq!(status.state, "failed");
    assert!(!status.leftover);
    assert!(status.port_in_use_by_other);
    server.await.unwrap();
}

#[test]
fn local_hub_is_wanted_only_while_selected_or_kept_running() {
    let mut config = remote_selected_with_local_saved();
    assert!(!local_wanted(&config));
    config.keep_local_hub_running = true;
    assert!(local_wanted(&config));
    config.keep_local_hub_running = false;
    config.active = Some("local".into());
    assert!(local_wanted(&config));
    // Without a saved local connection there is no local hub to run.
    config.connections.retain(|connection| !connection.local);
    config.keep_local_hub_running = true;
    assert!(!local_wanted(&config));
}

#[cfg(unix)]
#[tokio::test]
async fn local_hub_does_not_start_while_another_hub_is_selected() {
    use std::os::unix::fs::PermissionsExt;
    let temporary = tempfile::tempdir().unwrap();
    let marker = temporary.path().join("hub-launched");
    let executable = temporary.path().join("wx");
    std::fs::write(
        &executable,
        format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let desktop = fixture(temporary.path(), remote_selected_with_local_saved());
    desktop.resume_local().await.unwrap();
    assert!(!marker.exists(), "the local hub started while unused");
    assert!(desktop
        .inner
        .lock()
        .await
        .local_status
        .local_error_message()
        .is_none());
}

#[cfg(unix)]
#[test]
fn an_ending_app_signals_its_hub_even_while_it_starts() {
    use std::os::unix::process::ExitStatusExt;
    let temporary = tempfile::tempdir().unwrap();
    let desktop = fixture(temporary.path(), Config::default());
    // Stands in for a hub that has been spawned but is not ready yet.
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    desktop.hub_pid.store(child.id(), Ordering::Release);
    let started = std::time::Instant::now();
    desktop.stop_hub_now();
    assert!(started.elapsed() < EXIT_WAIT);
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
    assert_eq!(desktop.hub_pid.load(Ordering::Acquire), 0);
    desktop.stop_hub_now();
}

#[cfg(unix)]
#[tokio::test]
async fn queued_local_start_cannot_launch_a_hub_after_quit_begins() {
    use std::os::unix::fs::PermissionsExt;

    for quit in [1, 2] {
        let temporary = tempfile::tempdir().unwrap();
        let marker = temporary.path().join("hub-launched");
        let executable = temporary.path().join("wx");
        std::fs::write(
            &executable,
            format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let desktop = fixture(
            temporary.path(),
            Config {
                local_port: 0,
                ..Config::default()
            },
        );
        desktop.quit.store(quit, Ordering::Release);
        assert!(desktop
            .start_local_unlocked(hub::fresh_key(), false)
            .await
            .is_err());
        assert!(
            !marker.exists(),
            "a queued bootstrap launched a hub during quit"
        );
        assert!(!desktop.data.exists(), "shutdown must not create hub state");
        assert!(desktop.inner.lock().await.hub.is_none());
    }
}

#[tokio::test]
#[ignore = "requires WX_BINARY and an isolated, unlocked system credential store"]
async fn local_hub_resumes_without_changing_the_selected_remote_connection() {
    let binary = PathBuf::from(std::env::var_os("WX_BINARY").expect("WX_BINARY is required"));
    let temporary = wechat_platform::private_tempdir("desktop-background-").unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = Config {
        local_port: listener.local_addr().unwrap().port(),
        active: Some("remote".into()),
        ..Config::default()
    };
    drop(listener);
    if config.local_port == config.network_port {
        config.network_port += 1;
    }
    config.connections.push(hub::local_connection(&config));
    config.connections.push(Connection {
        id: "remote".into(),
        name: "Fixture remote".into(),
        endpoint: "http://127.0.0.1:6123".into(),
        local: false,
        server_id: None,
        certificate: None,
    });
    let installation = config.installation_id.clone();
    let key = hub::fresh_key();
    credentials::write(&installation, "local", &key).unwrap();
    let config_file = temporary.path().join("desktop.json");
    config.save(&config_file).unwrap();
    let desktop = Desktop::new(
        None,
        config,
        config_file,
        temporary.path().join("hub"),
        binary.parent().unwrap().to_owned(),
    );
    // Off by default: the local hub runs only while it is selected.
    desktop.resume_local().await.unwrap();
    assert!(desktop.inner.lock().await.hub.is_none());
    desktop.inner.lock().await.config.keep_local_hub_running = true;
    desktop.resume_local().await.unwrap();
    assert_ne!(desktop.hub_pid.load(Ordering::Acquire), 0);
    {
        let inner = desktop.inner.lock().await;
        assert_eq!(inner.config.active.as_deref(), Some("remote"));
        assert!(inner.active.is_none());
        let hub = inner.hub.as_ref().unwrap();
        assert_eq!(
            hub::identity(&hub.connection, &key).await.unwrap()["serverId"],
            hub.identity["serverId"]
        );
    }
    desktop.stop().await.unwrap();
    credentials::remove(&installation, "local").unwrap();
}
