use super::*;
use clap::CommandFactory;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::io::AsyncReadExt as _;

fn sample_rpc_cmd(key: &str) -> UnsafeCommand {
    UnsafeCommand::Rpc {
        cgi: 222,
        path: "/cgi-bin/micromsg-bin/sendappmsg".into(),
        body_file: None,
        body_base64: Some("CAA=".into()),
        body_hex: None,
        prepend_base_request: false,
        base_request_scene: None,
        timeout: 5,
        idempotency_key: Some(key.into()),
        out_file: None,
        out_format: ReplyOutputFormat::Base64,
        yes: true,
    }
}

fn remote_for(addr: std::net::SocketAddr) -> Remote {
    Remote::from_parts(
        Remote::build_http(None).unwrap(),
        reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
        "token",
        Some("acct".into()),
    )
}

#[test]
fn unsafe_command_is_hidden_from_top_level_help_and_all_completions() {
    let mut cmd = Cli::command();
    let mut top_help = Vec::new();
    cmd.write_long_help(&mut top_help).unwrap();
    let top_help = String::from_utf8(top_help).unwrap();
    assert!(
        !top_help.contains("unsafe"),
        "wx --help must not show unsafe: {top_help}"
    );

    for shell in [
        completions::CompletionShell::Bash,
        completions::CompletionShell::Zsh,
        completions::CompletionShell::Fish,
        completions::CompletionShell::PowerShell,
    ] {
        let script = String::from_utf8(completions::render(shell)).unwrap();
        assert!(
            !script.contains("unsafe"),
            "{shell:?} completion must not mention unsafe"
        );
    }

    // Direct help works and carries plain warnings.
    let unsafe_cmd = cmd.find_subcommand_mut("unsafe").unwrap();
    let rpc_cmd = unsafe_cmd.find_subcommand_mut("rpc").unwrap();
    let mut rpc_help = Vec::new();
    rpc_cmd.write_long_help(&mut rpc_help).unwrap();
    let rpc_help = String::from_utf8(rpc_help).unwrap();
    assert!(rpc_help.contains("UNSUPPORTED"));
    assert!(rpc_help.contains("payment"));
    assert!(rpc_help.contains("break your live daemon session"));
    assert!(rpc_help.contains("not a security boundary"));

    // Verify all three mutually-exclusive body inputs parse cleanly via clap.
    for args in [
        vec![
            "wx",
            "unsafe",
            "rpc",
            "--cgi",
            "222",
            "--path",
            "/cgi-bin/x",
            "--body-file",
            "req.bin",
            "--out-file",
            "rep.bin",
            "--yes",
        ],
        vec![
            "wx",
            "unsafe",
            "rpc",
            "--cgi",
            "222",
            "--path",
            "/cgi-bin/x",
            "--body-base64",
            "CAA=",
            "--yes",
        ],
        vec![
            "wx",
            "unsafe",
            "rpc",
            "--cgi",
            "222",
            "--path",
            "/cgi-bin/x",
            "--body-hex",
            "0800",
            "--out-format",
            "hex",
            "--yes",
        ],
    ] {
        Cli::try_parse_from(args).unwrap();
    }
    assert!(Cli::try_parse_from([
        "wx",
        "unsafe",
        "rpc",
        "--cgi",
        "222",
        "--path",
        "/cgi-bin/x",
        "--yes",
    ])
    .is_err());
}

#[test]
fn hex_and_base64_errors_never_echo_secret_markers() {
    let err = read_body_input(None, Some("!!!SECRET_B64_MARKER_99!!!"), None).unwrap_err();
    assert!(!format!("{err:#}").contains("SECRET_B64_MARKER_99"));

    let err = read_body_input(None, None, Some("zzSECRET_HEX_MARKER_99")).unwrap_err();
    assert!(!format!("{err:#}").contains("SECRET_HEX_MARKER_99"));

    let ok = read_body_input(None, None, Some("0x0a020800")).unwrap();
    assert_eq!(ok.as_slice(), &[0x0a, 0x02, 0x08, 0x00]);
    assert_eq!(encode_hex(&ok), "0a020800");
}

#[tokio::test]
async fn rpc_refuses_without_yes_and_writes_private_out_file_on_success() {
    let dir = tempfile::tempdir().unwrap();
    let body_path = dir.path().join("req.bin");
    std::fs::write(&body_path, b"synthetic-request").unwrap();
    let out_path = dir.path().join("reply.bin");

    let dummy_remote = Remote::from_parts(
        Remote::build_http(None).unwrap(),
        reqwest::Url::parse("http://127.0.0.1:1/").unwrap(),
        "token",
        Some("acct".into()),
    );
    let err = run(
        &dummy_remote,
        UnsafeCommand::Rpc {
            cgi: 222,
            path: "/cgi-bin/micromsg-bin/sendappmsg".into(),
            body_file: Some(body_path.clone()),
            body_base64: None,
            body_hex: None,
            prepend_base_request: false,
            base_request_scene: None,
            timeout: 10,
            idempotency_key: Some("k-no-yes".into()),
            out_file: None,
            out_format: ReplyOutputFormat::Base64,
            yes: false,
        },
        Output::new(false),
    )
    .await
    .unwrap_err();
    let described = outcome::describe(&err);
    assert_eq!(described.exit, 2);
    assert_eq!(described.code, "confirmation_required");

    // Spin up a tiny mock daemon endpoint and verify --out-file writes private bytes.
    let reply_payload = b"synthetic-reply-bytes".to_vec();
    let reply_b64 = base64::engine::general_purpose::STANDARD.encode(&reply_payload);
    let app = axum::Router::new().route(
        "/v1/accounts/acct/unsafe/rpc",
        axum::routing::post(move || {
            let reply_b64 = reply_b64.clone();
            async move {
                axum::Json(json!({
                    "transport": "short",
                    "cgi": 222,
                    "path": "/cgi-bin/micromsg-bin/sendappmsg",
                    "replyBase64": reply_b64,
                    "replyBytes": 21,
                    "cookieUpdated": true
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let res = run(
        &remote_for(addr),
        UnsafeCommand::Rpc {
            cgi: 222,
            path: "/cgi-bin/micromsg-bin/sendappmsg".into(),
            body_file: Some(body_path),
            body_base64: None,
            body_hex: None,
            prepend_base_request: false,
            base_request_scene: None,
            timeout: 10,
            idempotency_key: Some("k-ok".into()),
            out_file: Some(out_path.clone()),
            out_format: ReplyOutputFormat::Base64,
            yes: true,
        },
        Output::new(true),
    )
    .await
    .unwrap();
    assert!(res.is_none());
    assert_eq!(std::fs::read(&out_path).unwrap(), reply_payload);
    #[cfg(unix)]
    {
        let mode = std::fs::metadata(&out_path).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    server.abort();
}

#[tokio::test]
async fn out_file_validation_and_body_file_errors_fail_before_sending_with_exit_2() {
    let dir = tempfile::tempdir().unwrap();
    let body_path = dir.path().join("req.bin");
    std::fs::write(&body_path, b"synthetic").unwrap();

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let app = axum::Router::new().route(
        "/v1/accounts/acct/unsafe/rpc",
        axum::routing::post(move || {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            async { axum::http::StatusCode::OK }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let remote = remote_for(addr);

    let mut bad_targets = vec![dir.path().join("nope/reply.bin"), dir.path().to_path_buf()];
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let target = dir.path().join("real.bin");
        std::fs::write(&target, b"old").unwrap();
        let link = dir.path().join("link.bin");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        bad_targets.push(link);

        // Unwritable parent directory must fail pre-submit (before sending any RPC).
        if unsafe { libc::geteuid() } != 0 {
            let ro_dir = dir.path().join("readonly");
            std::fs::create_dir(&ro_dir).unwrap();
            std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
            bad_targets.push(ro_dir.join("reply.bin"));
        }
    }

    for dest in bad_targets {
        let err = run(
            &remote,
            UnsafeCommand::Rpc {
                cgi: 222,
                path: "/cgi-bin/micromsg-bin/sendappmsg".into(),
                body_file: Some(body_path.clone()),
                body_base64: None,
                body_hex: None,
                prepend_base_request: false,
                base_request_scene: None,
                timeout: 10,
                idempotency_key: Some("k-bad-out".into()),
                out_file: Some(dest),
                out_format: ReplyOutputFormat::Base64,
                yes: true,
            },
            Output::new(true),
        )
        .await
        .unwrap_err();
        let d = outcome::describe(&err);
        assert_eq!(d.exit, 2);
        assert_eq!(d.code, "invalid_configuration_or_input");
    }

    // Missing --body-file also maps to exit 2 instead of exit 1.
    let err = run(
        &remote,
        UnsafeCommand::Rpc {
            cgi: 222,
            path: "/cgi-bin/micromsg-bin/sendappmsg".into(),
            body_file: Some(dir.path().join("missing-body.bin")),
            body_base64: None,
            body_hex: None,
            prepend_base_request: false,
            base_request_scene: None,
            timeout: 10,
            idempotency_key: Some("k-missing-body".into()),
            out_file: None,
            out_format: ReplyOutputFormat::Base64,
            yes: true,
        },
        Output::new(true),
    )
    .await
    .unwrap_err();
    let d = outcome::describe(&err);
    assert_eq!(d.exit, 2);
    assert_eq!(d.code, "invalid_configuration_or_input");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    server.abort();
}

#[tokio::test]
async fn post_accept_drop_and_proxy_504_map_to_exit_8_while_connect_refused_stays_exit_3() {
    // 1. Server accepts connection and closes immediately after reading request -> exit 8.
    let drop_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let drop_addr = drop_listener.local_addr().unwrap();
    let drop_task = tokio::spawn(async move {
        if let Ok((mut sock, _)) = drop_listener.accept().await {
            let mut buf = [0u8; 512];
            let _ = sock.read(&mut buf).await;
            drop(sock);
        }
    });
    let err = run(
        &remote_for(drop_addr),
        sample_rpc_cmd("k-drop-cli"),
        Output::new(true),
    )
    .await
    .unwrap_err();
    let d = outcome::describe(&err);
    assert_eq!(d.exit, 8);
    assert_eq!(d.code, "unsafe_rpc_uncertain");
    assert!(!d.retryable);
    assert!(d.message.contains("k-drop-cli"));
    drop_task.abort();

    // 2. Bare proxy 504 with no daemon JSON error -> exit 8, retryable: false.
    let app = axum::Router::new().route(
        "/v1/accounts/acct/unsafe/rpc",
        axum::routing::post(|| async { (axum::http::StatusCode::GATEWAY_TIMEOUT, "timeout") }),
    );
    let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let proxy_task = tokio::spawn(async move {
        let _ = axum::serve(proxy_listener, app).await;
    });
    let err = run(
        &remote_for(proxy_addr),
        sample_rpc_cmd("k-proxy-504"),
        Output::new(true),
    )
    .await
    .unwrap_err();
    let d = outcome::describe(&err);
    assert_eq!(d.exit, 8);
    assert_eq!(d.code, "unsafe_rpc_uncertain");
    assert!(!d.retryable);
    assert!(d.message.contains("k-proxy-504"));
    proxy_task.abort();

    // 3. Pre-connect ECONNREFUSED stays exit 3 (retryable: true).
    let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);
    let err = run(
        &remote_for(closed_addr),
        sample_rpc_cmd("k-refused"),
        Output::new(true),
    )
    .await
    .unwrap_err();
    let d = outcome::describe(&err);
    assert_eq!(d.exit, 3);
    assert!(d.retryable);
}

#[tokio::test]
async fn malformed_2xx_bad_base64_and_post_submit_out_file_failure_exit_8_with_key() {
    // 1. Malformed 2xx JSON reply -> exit 8, unsafe_rpc_uncertain, retryable: false, cites key.
    let app = axum::Router::new().route(
        "/v1/accounts/acct/unsafe/rpc",
        axum::routing::post(|| async { (axum::http::StatusCode::OK, "not-json") }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let err = run(
        &remote_for(addr),
        sample_rpc_cmd("k-malformed-json"),
        Output::new(true),
    )
    .await
    .unwrap_err();
    let d = outcome::describe(&err);
    assert_eq!(d.exit, 8);
    assert_eq!(d.code, "unsafe_rpc_uncertain");
    assert!(!d.retryable);
    assert!(d.message.contains("k-malformed-json"));
    server.abort();

    // 2. Valid 2xx JSON with bad replyBase64 -> exit 8, unsafe_rpc_uncertain, retryable: false.
    let app = axum::Router::new().route(
        "/v1/accounts/acct/unsafe/rpc",
        axum::routing::post(|| async {
            axum::Json(json!({
                "transport": "short",
                "cgi": 222,
                "path": "/cgi-bin/micromsg-bin/sendappmsg",
                "replyBase64": "!!!not-base64!!!",
                "replyBytes": 4,
                "cookieUpdated": false
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let err = run(
        &remote_for(addr),
        sample_rpc_cmd("k-bad-b64"),
        Output::new(true),
    )
    .await
    .unwrap_err();
    let d = outcome::describe(&err);
    assert_eq!(d.exit, 8);
    assert_eq!(d.code, "unsafe_rpc_uncertain");
    assert!(!d.retryable);
    assert!(d.message.contains("k-bad-b64"));
    server.abort();

    // 3. Post-submit --out-file persist failure (destination replaced with a directory during
    // the RPC) -> exit 8, distinct unsafe_rpc_output_write_failed, retryable: false, cites key.
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("reply.bin");
    let dest_srv = dest.clone();
    let app = axum::Router::new().route(
        "/v1/accounts/acct/unsafe/rpc",
        axum::routing::post(move || {
            let dest_srv = dest_srv.clone();
            async move {
                // Simulate destination becoming unwritable/a directory while the RPC ran.
                std::fs::create_dir(&dest_srv).unwrap();
                axum::Json(json!({
                    "transport": "short",
                    "cgi": 222,
                    "path": "/cgi-bin/micromsg-bin/sendappmsg",
                    "replyBase64": base64::engine::general_purpose::STANDARD.encode(b"done"),
                    "replyBytes": 4,
                    "cookieUpdated": false
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let err = run(
        &remote_for(addr),
        UnsafeCommand::Rpc {
            cgi: 222,
            path: "/cgi-bin/micromsg-bin/sendappmsg".into(),
            body_file: None,
            body_base64: Some("CAA=".into()),
            body_hex: None,
            prepend_base_request: false,
            base_request_scene: None,
            timeout: 5,
            idempotency_key: Some("k-write-fail".into()),
            out_file: Some(dest),
            out_format: ReplyOutputFormat::Base64,
            yes: true,
        },
        Output::new(true),
    )
    .await
    .unwrap_err();
    let d = outcome::describe(&err);
    assert_eq!(d.exit, 8);
    assert_eq!(d.code, "unsafe_rpc_output_write_failed");
    assert!(!d.retryable);
    assert!(d.message.contains("k-write-fail"));
    assert!(d.message.contains("completed"));
    // The private temp file must be kept and named in the error so the caller can recover the reply.
    let kept_path = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|p| p.is_file())
        .expect("private temp file should be kept after post-submit persist failure");
    assert_eq!(std::fs::read(&kept_path).unwrap(), b"done");
    assert!(d.message.contains(&kept_path.display().to_string()));
    server.abort();
}
