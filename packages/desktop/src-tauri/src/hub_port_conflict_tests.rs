use crate::{
    config::{Config, Connection},
    hub,
};
use rand::RngCore;
use serde_json::Value;
use std::{
    collections::HashSet,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Command as StdCommand, Output, Stdio},
    sync::{atomic::AtomicU32, Mutex, OnceLock},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener as TokioTcpListener,
    process::{Child, Command},
};

/// Disjoint from defaults 6174/6175, PR #1417's 16_384..32_768 test range,
/// and Linux/macOS/Windows ephemeral ranges so parallel tests never collide.
const CONFLICT_PORT_START: u16 = 10_000;
const CONFLICT_PORT_END: u16 = 16_000;
const CONFLICT_PORT_COUNT: u16 = CONFLICT_PORT_END - CONFLICT_PORT_START;

struct ConflictPortPool {
    next_offset: u16,
    used: HashSet<u16>,
}

impl ConflictPortPool {
    fn new() -> Self {
        let offset = (rand::rngs::OsRng.next_u32() % u32::from(CONFLICT_PORT_COUNT)) as u16;
        Self {
            next_offset: offset,
            used: HashSet::new(),
        }
    }

    fn reserve(&mut self) -> u16 {
        for _ in 0..CONFLICT_PORT_COUNT {
            let candidate = CONFLICT_PORT_START + self.next_offset;
            self.next_offset = (self.next_offset + 1) % CONFLICT_PORT_COUNT;
            if !self.used.contains(&candidate) && both_addresses_free(candidate) {
                self.used.insert(candidate);
                return candidate;
            }
        }
        panic!("unable to reserve a free non-ephemeral port in 10000..16000");
    }
}

fn both_addresses_free(port: u16) -> bool {
    let Ok(local) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)) else {
        return false;
    };
    drop(local);
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_ok()
}

fn reserve_port() -> u16 {
    static POOL: OnceLock<Mutex<ConflictPortPool>> = OnceLock::new();
    let mut pool = POOL
        .get_or_init(|| Mutex::new(ConflictPortPool::new()))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    pool.reserve()
}

fn wx_binary() -> PathBuf {
    PathBuf::from(std::env::var_os("WX_BINARY").expect("WX_BINARY is required"))
}

enum ServeOutcome {
    Ready {
        child: Child,
        stderr: String,
    },
    Exited {
        status: std::process::ExitStatus,
        stderr: String,
    },
}

fn strip_agent_env(command: &mut Command) {
    for variable in [
        "AGENT_WECHAT_TOKEN",
        "AGENT_WECHAT_TOKEN_FILE",
        "AGENT_WECHAT_SERVER_CONFIG",
        "AGENT_WECHAT_DATA_DIR",
        "AGENT_WECHAT_COMPUTER_NAME",
        "AGENT_WECHAT_CONFIG",
        "AGENT_WECHAT_URL",
        "AGENT_WECHAT_SERVER",
    ] {
        command.env_remove(variable);
    }
}

fn strip_agent_env_std(command: &mut StdCommand) {
    for variable in [
        "AGENT_WECHAT_TOKEN",
        "AGENT_WECHAT_TOKEN_FILE",
        "AGENT_WECHAT_SERVER_CONFIG",
        "AGENT_WECHAT_DATA_DIR",
        "AGENT_WECHAT_COMPUTER_NAME",
        "AGENT_WECHAT_CONFIG",
        "AGENT_WECHAT_URL",
        "AGENT_WECHAT_SERVER",
    ] {
        command.env_remove(variable);
    }
}

async fn spawn_wx_serve(
    binary: &Path,
    data: &Path,
    local_port: u16,
    network: Option<(u16, &Path, &Path)>,
    token: &str,
) -> ServeOutcome {
    let server_config = data.join("server.toml");
    if !server_config.exists() {
        wechat_platform::private_dir(data).unwrap();
        crate::config::private_write(&server_config, b"schemaVersion = 1\n").unwrap();
    }
    let mut command = Command::new(binary);
    command
        .args(["serve", "--exit-with-parent", "--json", "--data-dir"])
        .arg(data)
        .arg("--server-config")
        .arg(&server_config)
        .arg("--listen")
        .arg(format!("127.0.0.1:{local_port}"))
        .arg("--token-stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    strip_agent_env(&mut command);
    if let Some((net_port, cert, key)) = network {
        command
            .arg("--network-listen")
            .arg(format!("0.0.0.0:{net_port}"))
            .arg("--tls-cert-file")
            .arg(cert)
            .arg("--tls-key-file")
            .arg(key);
    }
    let mut child = command.spawn().expect("failed to spawn wx serve");
    let mut stdin = child.stdin.take().unwrap();
    if let Err(err) = stdin.write_all(token.as_bytes()).await {
        if err.kind() != std::io::ErrorKind::BrokenPipe {
            kill_child(child).await;
            panic!("failed writing token to wx serve stdin: {err}");
        }
    } else if let Err(err) = stdin.shutdown().await {
        if err.kind() != std::io::ErrorKind::BrokenPipe {
            kill_child(child).await;
            panic!("failed closing wx serve stdin: {err}");
        }
    }
    drop(stdin);

    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            kill_child(child).await;
            panic!("wx serve timed out without becoming ready or exiting; stderr={collected}");
        }
        match tokio::time::timeout(remaining, lines.next_line()).await {
            Ok(Ok(Some(line))) => {
                collected.push_str(&line);
                collected.push('\n');
                if serde_json::from_str::<Value>(&line)
                    .ok()
                    .and_then(|v| v.get("state").and_then(Value::as_str).map(str::to_owned))
                    .as_deref()
                    == Some("ready")
                {
                    return ServeOutcome::Ready {
                        child,
                        stderr: collected,
                    };
                }
            }
            Ok(Ok(None)) => {
                let status = child.wait().await.unwrap();
                return ServeOutcome::Exited {
                    status,
                    stderr: collected,
                };
            }
            Ok(Err(error)) => panic!("error reading wx serve stderr: {error}; stderr={collected}"),
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                panic!("wx serve timed out; stderr={collected}");
            }
        }
    }
}

async fn kill_child(mut child: Child) {
    let _ = child.kill().await;
    let _ = child.wait().await;
}

/// Parses the JSON error line emitted by `wx --json` and asserts its message
/// describes a socket bind conflict rather than an unrelated startup failure.
fn assert_bind_conflict_stderr(stderr: &str, context: &str) {
    let message = stderr
        .lines()
        .rev()
        .find_map(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|v| v.get("error")?.get("message")?.as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| {
            panic!("{context}: expected JSON error line in stderr, got: {stderr}");
        });
    let lower = message.to_ascii_lowercase();
    let is_bind_conflict = [
        "already in use",
        "only one usage",
        "access permissions",
        "os error 98",
        "os error 10048",
        "os error 10013",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    assert!(
        is_bind_conflict,
        "{context}: exited for a non-bind error ({message:?}); full stderr={stderr}"
    );
}

fn run_wx_daemon(
    binary: &Path,
    root: &Path,
    data: &Path,
    local_port: u16,
    network: Option<(u16, &Path, &Path)>,
    subcommand: &[&str],
) -> Output {
    let home = root.join("home");
    let config_home = home.join("config");
    let data_home = home.join("data-home");
    let runtime_dir = root.join("runtime");
    std::fs::create_dir_all(&config_home).unwrap();
    std::fs::create_dir_all(&data_home).unwrap();
    std::fs::create_dir_all(&runtime_dir).unwrap();
    let mut command = StdCommand::new(binary);
    command
        .arg("--json")
        .arg("--data-dir")
        .arg(data)
        .arg("--listen")
        .arg(format!("127.0.0.1:{local_port}"));
    if let Some((net_port, cert, key)) = network {
        command
            .arg("--network-listen")
            .arg(format!("0.0.0.0:{net_port}"))
            .arg("--tls-cert-file")
            .arg(cert)
            .arg("--tls-key-file")
            .arg(key);
    }
    command
        .args(subcommand)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", &config_home)
        .env("APPDATA", &config_home)
        .env("XDG_DATA_HOME", &data_home)
        .env("LOCALAPPDATA", &data_home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env_remove("DBUS_SESSION_BUS_ADDRESS");
    strip_agent_env_std(&mut command);
    command.output().expect("failed to execute wx daemon")
}

/// Wildcard then loopback: desktop `hub::start` pre-check must reject
/// `127.0.0.1:P` when another listener already holds `0.0.0.0:P`.
#[tokio::test]
#[ignore = "runs with WX_BINARY port-conflict suite so all Step 1 Windows repro cases execute in one pass"]
async fn desktop_precheck_rejects_port_already_bound_on_wildcard() {
    let port = reserve_port();
    let occupied = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).unwrap();
    let root = wechat_platform::private_tempdir("desktop-precheck-wildcard-").unwrap();
    let data = root.path().join("hub");
    let empty_bins = root.path().join("empty-bins");
    std::fs::create_dir_all(&empty_bins).unwrap();
    let config = Config {
        local_port: port,
        network_port: reserve_port(),
        network_enabled: false,
        ..Config::default()
    };
    let result = hub::start(
        &config,
        &data,
        &empty_bins,
        hub::fresh_key(),
        &AtomicU32::new(0),
    )
    .await;
    drop(occupied);
    let err = match result {
        Ok(mut started) => {
            let _ = hub::stop(&mut started).await;
            panic!("desktop hub::start succeeded while 0.0.0.0:{port} was bound");
        }
        Err(err) => err,
    };
    assert!(
        err.to_string().contains("local port is already in use"),
        "desktop pre-check did not reject 0.0.0.0:{port} as in use; got error: {err:#}"
    );
}

/// Wildcard then loopback: `wx serve --listen 127.0.0.1:P` must fail when
/// another listener already holds `0.0.0.0:P`.
#[tokio::test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
async fn hub_serve_local_rejects_port_already_bound_on_wildcard() {
    let binary = wx_binary();
    let port = reserve_port();
    let occupied = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).unwrap();
    let root = wechat_platform::private_tempdir("wx-serve-wildcard-first-").unwrap();
    let data = root.path().join("hub");
    let key = hub::fresh_key();
    let outcome = spawn_wx_serve(&binary, &data, port, None, key.as_str()).await;
    match outcome {
        ServeOutcome::Ready { child, stderr } => {
            let health = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap()
                .get(format!("http://127.0.0.1:{port}/health"))
                .send()
                .await
                .map(|r| r.status().as_u16());
            kill_child(child).await;
            drop(occupied);
            panic!(
                "wx serve --listen 127.0.0.1:{port} started while 0.0.0.0:{port} was already bound \
                 (health={health:?}); stderr={stderr}"
            );
        }
        ServeOutcome::Exited { status, stderr } => {
            drop(occupied);
            assert!(
                !status.success(),
                "wx serve exited successfully despite 0.0.0.0:{port} conflict; stderr={stderr}"
            );
            assert_bind_conflict_stderr(
                &stderr,
                &format!("wx serve --listen 127.0.0.1:{port} against 0.0.0.0:{port}"),
            );
        }
    }
}

/// Loopback then wildcard: `wx serve --network-listen 0.0.0.0:P` must fail when
/// another program already holds `127.0.0.1:P` (otherwise clients connecting to
/// `https://127.0.0.1:P` reach the wrong program while the hub reports ready).
#[tokio::test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
async fn hub_serve_network_rejects_port_already_bound_on_loopback() {
    let binary = wx_binary();
    let local_port = reserve_port();
    let net_port = reserve_port();
    let decoy = TokioTcpListener::bind((Ipv4Addr::LOCALHOST, net_port))
        .await
        .unwrap();
    let decoy_task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = decoy.accept().await {
            let mut buf = [0u8; 256];
            let _ = stream.read(&mut buf).await;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\nwrong-program")
                .await;
        }
    });

    let root = wechat_platform::private_tempdir("wx-serve-loopback-first-").unwrap();
    let data = root.path().join("hub");
    wechat_platform::private_dir(&data).unwrap();
    let (cert, key_path) = hub::tls_files(&data).unwrap();
    let token = hub::fresh_key();

    let outcome = spawn_wx_serve(
        &binary,
        &data,
        local_port,
        Some((net_port, &cert, &key_path)),
        token.as_str(),
    )
    .await;
    match outcome {
        ServeOutcome::Ready { child, stderr } => {
            let plain = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap()
                .get(format!("http://127.0.0.1:{net_port}/"))
                .send()
                .await
                .ok();
            let plain_body = match plain {
                Some(resp) => resp.text().await.ok(),
                None => None,
            };
            let cert_pem = std::fs::read_to_string(&cert).unwrap();
            let tls_conn = Connection {
                id: "net".into(),
                name: "net".into(),
                endpoint: format!("https://127.0.0.1:{net_port}"),
                local: false,
                server_id: None,
                certificate: Some(cert_pem),
            };
            let tls_err = hub::identity(&tls_conn, token.as_str())
                .await
                .err()
                .map(|e| format!("{e:#}"));
            kill_child(child).await;
            decoy_task.abort();
            panic!(
                "wx serve --network-listen 0.0.0.0:{net_port} started while 127.0.0.1:{net_port} \
                 was already bound (plain_body={plain_body:?}, tls_probe_err={tls_err:?}); \
                 stderr={stderr}"
            );
        }
        ServeOutcome::Exited { status, stderr } => {
            decoy_task.abort();
            assert!(
                !status.success(),
                "wx serve exited successfully despite 127.0.0.1:{net_port} conflict; stderr={stderr}"
            );
            assert_bind_conflict_stderr(
                &stderr,
                &format!(
                    "wx serve --network-listen 0.0.0.0:{net_port} against 127.0.0.1:{net_port}"
                ),
            );
        }
    }
}

/// Hub binds first, then another socket tries the opposite address (both
/// `0.0.0.0:net_port` -> `127.0.0.1:net_port` and `127.0.0.1:local_port` ->
/// `0.0.0.0:local_port`): both co-binds must fail.
#[tokio::test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
async fn hub_serve_listeners_prevent_later_opposite_address_cobind() {
    let binary = wx_binary();
    let local_port = reserve_port();
    let net_port = reserve_port();
    let root = wechat_platform::private_tempdir("wx-serve-hub-first-").unwrap();
    let data = root.path().join("hub");
    wechat_platform::private_dir(&data).unwrap();
    let (cert, key_path) = hub::tls_files(&data).unwrap();
    let token = hub::fresh_key();

    let outcome = spawn_wx_serve(
        &binary,
        &data,
        local_port,
        Some((net_port, &cert, &key_path)),
        token.as_str(),
    )
    .await;
    let ServeOutcome::Ready { child, stderr } = outcome else {
        let ServeOutcome::Exited { status, stderr } = outcome else {
            unreachable!();
        };
        panic!(
            "expected wx serve on free ports {local_port}/{net_port} to start; \
             exited with {status}, stderr={stderr}"
        );
    };

    let hijack_network = TcpListener::bind((Ipv4Addr::LOCALHOST, net_port));
    let shadow_local = TcpListener::bind((Ipv4Addr::UNSPECIFIED, local_port));
    let hijack_ok = hijack_network.is_ok();
    let shadow_ok = shadow_local.is_ok();
    drop(hijack_network);
    drop(shadow_local);
    kill_child(child).await;

    assert!(
        !hijack_ok && !shadow_ok,
        "opposite-address co-bind succeeded against live wx serve \
         (127.0.0.1:{net_port} over 0.0.0.0:{net_port}: succeeded={hijack_ok}; \
          0.0.0.0:{local_port} over 127.0.0.1:{local_port}: succeeded={shadow_ok}); \
         stderr={stderr}"
    );
}

struct DaemonConflictCase<'a> {
    data: &'a Path,
    local_port: u16,
    network: Option<(u16, &'a Path, &'a Path)>,
    subcommand: &'a [&'a str],
    occupied: TcpListener,
    expected_substrings: &'a [&'a str],
    label: String,
}

fn check_daemon_conflict(
    binary: &Path,
    root: &Path,
    case: DaemonConflictCase<'_>,
) -> Option<String> {
    let out = run_wx_daemon(
        binary,
        root,
        case.data,
        case.local_port,
        case.network,
        case.subcommand,
    );
    // Release the occupying socket before stopping any daemon that unexpectedly started.
    drop(case.occupied);
    if out.status.success() {
        let stop = run_wx_daemon(
            binary,
            root,
            case.data,
            case.local_port,
            case.network,
            &["daemon", "stop"],
        );
        let stop_note = if stop.status.success() {
            String::new()
        } else {
            format!(
                "; cleanup `daemon stop` also failed ({}): stdout={} stderr={}",
                stop.status,
                String::from_utf8_lossy(&stop.stdout),
                String::from_utf8_lossy(&stop.stderr)
            )
        };
        return Some(format!(
            "{} unexpectedly succeeded: stdout={} stderr={}{stop_note}",
            case.label,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if case
        .expected_substrings
        .iter()
        .any(|needle| !combined.contains(needle))
    {
        return Some(format!(
            "{} failed without expected substrings {:?}: {combined}",
            case.label, case.expected_substrings
        ));
    }
    None
}

/// Service port check (`wx daemon restart` -> `service::check_ports_free`) and
/// daemon start pre-check (`wx daemon start` -> `daemon::start_locked`) must
/// reject cross-address conflicts in both orders.
#[test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
fn wx_daemon_port_checks_reject_cross_address_conflicts() {
    let binary = wx_binary();
    let root = wechat_platform::private_tempdir("wx-daemon-port-checks-").unwrap();
    let mut failures = Vec::new();

    // Case A: wildcard 0.0.0.0:P bound -> `wx daemon restart` checks listen 127.0.0.1:P
    let port_a = reserve_port();
    let occupied_a = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port_a)).unwrap();
    let data_a = root.path().join("case-a");
    if let Some(err) = check_daemon_conflict(
        &binary,
        root.path(),
        DaemonConflictCase {
            data: &data_a,
            local_port: port_a,
            network: None,
            subcommand: &["daemon", "restart"],
            occupied: occupied_a,
            expected_substrings: &["already in use"],
            label: format!(
                "case A (0.0.0.0:{port_a} -> wx daemon restart --listen 127.0.0.1:{port_a})"
            ),
        },
    ) {
        failures.push(err);
    }

    // Case B: loopback 127.0.0.1:P bound -> `wx daemon restart` checks network-listen 0.0.0.0:P
    let local_port_b = reserve_port();
    let net_port_b = reserve_port();
    let occupied_b = TcpListener::bind((Ipv4Addr::LOCALHOST, net_port_b)).unwrap();
    let data_b = root.path().join("case-b");
    wechat_platform::private_dir(&data_b).unwrap();
    let (cert_b, key_b) = hub::tls_files(&data_b).unwrap();
    if let Some(err) = check_daemon_conflict(
        &binary,
        root.path(),
        DaemonConflictCase {
            data: &data_b,
            local_port: local_port_b,
            network: Some((net_port_b, &cert_b, &key_b)),
            subcommand: &["daemon", "restart"],
            occupied: occupied_b,
            expected_substrings: &["network listen address", "already in use"],
            label: format!(
                "case B (127.0.0.1:{net_port_b} -> wx daemon restart --network-listen 0.0.0.0:{net_port_b})"
            ),
        },
    ) {
        failures.push(err);
    }

    // Case C: wildcard 0.0.0.0:P bound -> `wx daemon start` checks listen 127.0.0.1:P
    let port_c = reserve_port();
    let occupied_c = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port_c)).unwrap();
    let data_c = root.path().join("case-c");
    if let Some(err) = check_daemon_conflict(
        &binary,
        root.path(),
        DaemonConflictCase {
            data: &data_c,
            local_port: port_c,
            network: None,
            subcommand: &["daemon", "start"],
            occupied: occupied_c,
            expected_substrings: &["daemon listener is occupied"],
            label: format!(
                "case C (0.0.0.0:{port_c} -> wx daemon start --listen 127.0.0.1:{port_c})"
            ),
        },
    ) {
        failures.push(err);
    }

    assert!(
        failures.is_empty(),
        "wx daemon port checks failed on cross-address conflicts:\n{}",
        failures.join("\n")
    );
}
