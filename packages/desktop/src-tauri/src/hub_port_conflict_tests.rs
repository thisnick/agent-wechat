use crate::{
    config::{Config, Connection},
    hub,
};
use rand::RngCore;
use serde_json::{json, Value};
#[cfg(any(windows, target_os = "linux"))]
use std::net::TcpListener;
use std::{
    collections::HashSet,
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    path::{Path, PathBuf},
    process::{Command as StdCommand, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
#[cfg(any(windows, target_os = "linux"))]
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
    let Ok(local) = wechat_platform::bind_tcp_exclusive((Ipv4Addr::LOCALHOST, port).into()) else {
        return false;
    };
    drop(local);
    wechat_platform::bind_tcp_exclusive((Ipv4Addr::UNSPECIFIED, port).into()).is_ok()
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

/// Stopping the hub after real local HTTP and network HTTPS traffic (both
/// server-closed `Connection: close` and active keep-alive connections) and
/// immediately restarting it on the same ports must succeed on every platform.
#[tokio::test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
async fn hub_serve_stop_and_immediate_restart_reuses_ports_after_traffic() {
    let binary = wx_binary();
    let binaries = binary
        .parent()
        .expect("WX_BINARY must live inside a parent directory");
    let local_port = reserve_port();
    let net_port = reserve_port();
    let root = wechat_platform::private_tempdir("hub-immediate-restart-").unwrap();
    let data = root.path().join("hub");
    let config = Config {
        local_port,
        network_port: net_port,
        network_enabled: true,
        ..Config::default()
    };
    let key = hub::fresh_key();
    let mut running = hub::start(&config, &data, binaries, key.clone(), &AtomicU32::new(0))
        .await
        .expect("initial hub::start on free ports must succeed");

    let local_conn = hub::local_connection(&config);
    let cert_pem = std::fs::read_to_string(data.join("network/certificate.pem")).unwrap();
    let net_conn = Connection {
        id: "net".into(),
        name: "net".into(),
        endpoint: format!("https://127.0.0.1:{net_port}"),
        local: false,
        server_id: None,
        certificate: Some(cert_pem),
    };

    // Exercise server-closed (`Connection: close`) and persistent keep-alive
    // traffic on both local HTTP and network HTTPS listeners so accepted
    // sockets enter TIME_WAIT on shutdown.
    let local_keep_alive = hub::http(&local_conn).unwrap();
    let net_keep_alive = hub::http(&net_conn).unwrap();
    for (label, client, endpoint) in [
        ("local", &local_keep_alive, local_conn.endpoint.as_str()),
        ("network", &net_keep_alive, net_conn.endpoint.as_str()),
    ] {
        let closed = client
            .get(format!("{endpoint}/v1/status"))
            .bearer_auth(key.as_str())
            .header(reqwest::header::CONNECTION, "close")
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .unwrap_or_else(|e| panic!("{label} Connection: close request failed: {e}"));
        assert!(
            closed.status().is_success(),
            "{label} Connection: close status was {}",
            closed.status()
        );
        let _ = closed.bytes().await.unwrap();

        let kept = client
            .get(format!("{endpoint}/v1/status"))
            .bearer_auth(key.as_str())
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .unwrap_or_else(|e| panic!("{label} keep-alive request failed: {e}"));
        assert!(
            kept.status().is_success(),
            "{label} keep-alive status was {}",
            kept.status()
        );
        let _ = kept.bytes().await.unwrap();
    }

    // Exercise an authenticated write on the local listener and read it back
    // over the TLS network listener.
    let created = local_keep_alive
        .post(format!("{}/v1/accounts", local_conn.endpoint))
        .bearer_auth(key.as_str())
        .json(&json!({ "id": "restart-traffic" }))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("POST /v1/accounts failed");
    assert_eq!(created.status().as_u16(), 201);
    let _ = created.bytes().await.unwrap();

    let listed = net_keep_alive
        .get(format!("{}/v1/accounts", net_conn.endpoint))
        .bearer_auth(key.as_str())
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("GET /v1/accounts over TLS failed");
    assert!(listed.status().is_success());
    let _ = listed.bytes().await.unwrap();

    let first_server_id = running.identity["serverId"].as_str().unwrap().to_owned();
    let first_generation = running.identity["ownershipGeneration"]
        .as_str()
        .unwrap()
        .to_owned();

    // Stop gracefully and immediately restart on the exact same ports while
    // `local_keep_alive` and `net_keep_alive` remain in scope.
    hub::stop(&mut running)
        .await
        .expect("graceful hub::stop must succeed");

    let mut restarted = hub::start(&config, &data, binaries, key.clone(), &AtomicU32::new(0))
        .await
        .unwrap_or_else(|err| {
            panic!(
                "immediate hub restart on ports {local_port}/{net_port} failed after traffic: \
                 {err:#}"
            )
        });

    let local_after = hub::identity(&local_conn, key.as_str())
        .await
        .expect("restarted local HTTP listener must answer /v1/status");
    let net_after = hub::identity(&net_conn, key.as_str())
        .await
        .expect("restarted network HTTPS listener must answer /v1/status");
    assert_eq!(
        local_after["serverId"].as_str(),
        Some(first_server_id.as_str())
    );
    assert_eq!(
        net_after["serverId"].as_str(),
        Some(first_server_id.as_str())
    );
    assert_ne!(
        local_after["ownershipGeneration"].as_str(),
        Some(first_generation.as_str())
    );

    drop(local_keep_alive);
    drop(net_keep_alive);
    hub::stop(&mut restarted)
        .await
        .expect("final hub::stop must succeed");
}

/// Opens a raw HTTP/1.1 connection, completes `GET /v1/status` with the given
/// `Connection` header, verifies `200 OK` (and optionally waits for server EOF
/// so the hub has already closed its side before shutdown begins), and returns
/// the socket open without closing it.
fn open_http_status(port: u16, token: &str, connection: &str, expect_eof: bool) -> TcpStream {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .unwrap_or_else(|e| panic!("connect to 127.0.0.1:{port} failed: {e}"));
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {token}\r\nConnection: {connection}\r\n\r\n"
    )
    .unwrap();
    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        let n = stream.read(&mut chunk).expect("read HTTP status headers");
        assert!(n > 0, "unexpected EOF while reading HTTP status headers");
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = String::from_utf8_lossy(&raw[..header_end]);
    assert!(
        headers.starts_with("HTTP/1.1 200 OK\r\n"),
        "expected HTTP 200 OK, got: {headers}"
    );
    let content_length: usize = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())
                .flatten()
        })
        .expect("missing Content-Length header");
    while raw.len() < header_end + content_length {
        let n = stream.read(&mut chunk).expect("read HTTP status body");
        assert!(n > 0, "unexpected EOF while reading HTTP status body");
        raw.extend_from_slice(&chunk[..n]);
    }
    if expect_eof {
        let n = stream
            .read(&mut chunk)
            .expect("read server EOF after Connection: close response");
        assert_eq!(n, 0, "expected server FIN after Connection: close response");
    }
    stream
}

/// Stopping the hub and immediately restarting on the exact same ports must
/// succeed even when a client holds its connection open and never closes its
/// side (which otherwise leaves a Windows socket in `FIN_WAIT_2` blocking
/// `SO_EXCLUSIVEADDRUSE`).
#[tokio::test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
async fn hub_serve_stop_and_immediate_restart_with_lingering_client() {
    let binary = wx_binary();
    let binaries = binary
        .parent()
        .expect("WX_BINARY must live inside a parent directory");
    let local_port = reserve_port();
    let net_port = reserve_port();
    let root = wechat_platform::private_tempdir("hub-lingering-restart-").unwrap();
    let data = root.path().join("hub");
    let config = Config {
        local_port,
        network_port: net_port,
        network_enabled: true,
        ..Config::default()
    };
    let key = hub::fresh_key();
    let mut running = hub::start(&config, &data, binaries, key.clone(), &AtomicU32::new(0))
        .await
        .expect("initial hub::start on free ports must succeed");

    let local_conn = hub::local_connection(&config);
    let cert_pem = std::fs::read_to_string(data.join("network/certificate.pem")).unwrap();
    let net_conn = Connection {
        id: "net".into(),
        name: "net".into(),
        endpoint: format!("https://127.0.0.1:{net_port}"),
        local: false,
        server_id: None,
        certificate: Some(cert_pem),
    };
    let first_server_id = running.identity["serverId"].as_str().unwrap().to_owned();
    let first_generation = running.identity["ownershipGeneration"]
        .as_str()
        .unwrap()
        .to_owned();

    // Hold both an idle HTTP/1.1 keep-alive connection and a pre-shutdown
    // `Connection: close` socket (where the hub already sent FIN before
    // shutdown began) on local_port without ever closing either side. On
    // Windows also hold an unhandshaked TCP socket on net_port to exercise
    // TrackedAcceptor's handshake cancellation (Unix keeps RustlsAcceptor's
    // unmodified 10 s handshake timeout).
    let lingering_local = open_http_status(local_port, key.as_str(), "keep-alive", false);
    let lingering_local_closed = open_http_status(local_port, key.as_str(), "close", true);
    #[cfg(windows)]
    let lingering_net = TcpStream::connect((Ipv4Addr::LOCALHOST, net_port))
        .expect("connect lingering client to network port");

    hub::stop(&mut running)
        .await
        .expect("hub::stop must complete promptly with lingering clients");

    let mut restarted = hub::start(&config, &data, binaries, key.clone(), &AtomicU32::new(0))
        .await
        .unwrap_or_else(|err| {
            panic!(
                "immediate hub restart on ports {local_port}/{net_port} failed while old \
                 clients held their connections open: {err:#}"
            )
        });

    let local_after = hub::identity(&local_conn, key.as_str())
        .await
        .expect("restarted local HTTP listener must answer /v1/status");
    let net_after = hub::identity(&net_conn, key.as_str())
        .await
        .expect("restarted network HTTPS listener must answer /v1/status");
    assert_eq!(
        local_after["serverId"].as_str(),
        Some(first_server_id.as_str())
    );
    assert_eq!(
        net_after["serverId"].as_str(),
        Some(first_server_id.as_str())
    );
    assert_ne!(
        local_after["ownershipGeneration"].as_str(),
        Some(first_generation.as_str())
    );

    drop(lingering_local);
    drop(lingering_local_closed);
    #[cfg(windows)]
    drop(lingering_net);
    hub::stop(&mut restarted)
        .await
        .expect("final hub::stop must succeed");
}

/// `wx daemon restart` must succeed immediately on the exact same ports even
/// when clients hold connections open to the old daemon and never close them.
#[tokio::test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
async fn wx_daemon_restart_reuses_ports_with_lingering_client() {
    let binary = wx_binary();
    let local_port = reserve_port();
    let net_port = reserve_port();
    let root = wechat_platform::private_tempdir("wx-daemon-lingering-restart-").unwrap();
    let data = root.path().join("daemon");
    wechat_platform::private_dir(&data).unwrap();
    let (cert, key_path) = hub::tls_files(&data).unwrap();
    let mut guard = DaemonGuard::new(&binary, root.path(), &data, local_port);

    let start = run_wx_daemon_bounded(
        &binary,
        root.path(),
        &data,
        local_port,
        Some((net_port, &cert, &key_path)),
        &["daemon", "start"],
        Duration::from_secs(35),
    );
    assert!(
        !start.timed_out && start.status.is_some_and(|s| s.success()),
        "initial wx daemon start failed (timed_out={}, status={:?}): stdout={} stderr={}",
        start.timed_out,
        start.status,
        start.stdout,
        start.stderr
    );
    let initial: Value = serde_json::from_str(&start.stdout)
        .unwrap_or_else(|e| panic!("invalid initial daemon JSON ({e}): {}", start.stdout));
    let first_server_id = initial["serverId"].as_str().unwrap().to_owned();
    let first_generation = initial["ownershipGeneration"].as_str().unwrap().to_owned();
    let token = std::fs::read_to_string(data.join("api-token")).expect("read api-token");
    let token = token.trim();

    let lingering_local = open_http_status(local_port, token, "keep-alive", false);
    let lingering_local_closed = open_http_status(local_port, token, "close", true);
    #[cfg(windows)]
    let lingering_net = TcpStream::connect((Ipv4Addr::LOCALHOST, net_port))
        .expect("connect lingering client to daemon network port");

    let restart = run_wx_daemon_bounded(
        &binary,
        root.path(),
        &data,
        local_port,
        Some((net_port, &cert, &key_path)),
        &["daemon", "restart", "--timeout", "15"],
        Duration::from_secs(60),
    );
    assert!(
        !restart.timed_out && restart.status.is_some_and(|s| s.success()),
        "wx daemon restart failed while clients held connections open \
         (timed_out={}, status={:?}): stdout={} stderr={}",
        restart.timed_out,
        restart.status,
        restart.stdout,
        restart.stderr
    );
    let restarted: Value = serde_json::from_str(&restart.stdout)
        .unwrap_or_else(|e| panic!("invalid restarted daemon JSON ({e}): {}", restart.stdout));
    assert_eq!(restarted["state"].as_str(), Some("ready"));
    assert_eq!(
        restarted["serverId"].as_str(),
        Some(first_server_id.as_str())
    );
    assert_ne!(
        restarted["ownershipGeneration"].as_str(),
        Some(first_generation.as_str())
    );

    let local_conn = Connection {
        id: "local".into(),
        name: "local".into(),
        endpoint: format!("http://127.0.0.1:{local_port}"),
        local: true,
        server_id: None,
        certificate: None,
    };
    let cert_pem = std::fs::read_to_string(&cert).unwrap();
    let net_conn = Connection {
        id: "net".into(),
        name: "net".into(),
        endpoint: format!("https://127.0.0.1:{net_port}"),
        local: false,
        server_id: None,
        certificate: Some(cert_pem),
    };
    let local_after = hub::identity(&local_conn, token)
        .await
        .expect("restarted daemon local HTTP must answer /v1/status");
    let net_after = hub::identity(&net_conn, token)
        .await
        .expect("restarted daemon network HTTPS must answer /v1/status");
    assert_eq!(
        local_after["ownershipGeneration"].as_str(),
        restarted["ownershipGeneration"].as_str()
    );
    assert_eq!(
        net_after["ownershipGeneration"].as_str(),
        restarted["ownershipGeneration"].as_str()
    );

    drop(lingering_local);
    drop(lingering_local_closed);
    #[cfg(windows)]
    drop(lingering_net);
    if let Some(note) = guard.stop_now() {
        panic!("final daemon cleanup failed: {note}");
    }
}

// The cross-address conflict tests below cover Windows (the target bug) and
// Linux (which already rejects 0.0.0.0:P + 127.0.0.1:P co-binds); macOS keeps
// standard BSD SO_REUSEADDR semantics unchanged.

#[cfg(windows)]
const WSAEACCES: i32 = 10013;
#[cfg(windows)]
const WSAEADDRINUSE: i32 = 10048;
#[cfg(target_os = "linux")]
const EADDRINUSE: i32 = 98;

#[cfg(any(windows, target_os = "linux"))]
fn is_port_conflict_io_error(error: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(WSAEADDRINUSE | WSAEACCES))
    }
    #[cfg(target_os = "linux")]
    {
        error.raw_os_error() == Some(EADDRINUSE) && error.kind() == std::io::ErrorKind::AddrInUse
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn is_port_conflict_os_code(code: i32) -> bool {
    #[cfg(windows)]
    {
        matches!(code, WSAEADDRINUSE | WSAEACCES)
    }
    #[cfg(target_os = "linux")]
    {
        code == EADDRINUSE
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn extract_os_error_code(message: &str) -> Option<i32> {
    let (_, tail) = message.rsplit_once("(os error ")?;
    let (digits, _) = tail.split_once(')')?;
    digits.parse::<i32>().ok()
}

#[cfg(any(windows, target_os = "linux"))]
struct CliJsonError {
    code: String,
    message: String,
}

#[cfg(any(windows, target_os = "linux"))]
fn parse_cli_json_error(stderr: &str) -> Option<CliJsonError> {
    stderr.lines().rev().find_map(|line| {
        let value = serde_json::from_str::<Value>(line).ok()?;
        let err = value.get("error")?;
        Some(CliJsonError {
            code: err.get("code")?.as_str()?.to_owned(),
            message: err.get("message")?.as_str()?.to_owned(),
        })
    })
}

/// Validates a `wx --json` failure across a process boundary by exit code,
/// structured JSON error code, and the OS error code reported by `io::Error`.
#[cfg(any(windows, target_os = "linux"))]
fn validate_bind_conflict_cli_error(
    status: ExitStatus,
    stderr: &str,
    expected_address: Option<&str>,
    context: &str,
) -> Result<(), String> {
    if status.code() != Some(2) {
        return Err(format!(
            "{context}: expected exit code 2 (invalid_configuration_or_input), got {status}; \
             stderr={stderr}"
        ));
    }
    let Some(parsed) = parse_cli_json_error(stderr) else {
        return Err(format!(
            "{context}: expected JSON error line in stderr, got: {stderr}"
        ));
    };
    if parsed.code != "invalid_configuration_or_input" {
        return Err(format!(
            "{context}: expected error.code=\"invalid_configuration_or_input\", got {:?} \
             (message={:?}); stderr={stderr}",
            parsed.code, parsed.message
        ));
    }
    let os_code = extract_os_error_code(&parsed.message);
    if !os_code.is_some_and(is_port_conflict_os_code) {
        return Err(format!(
            "{context}: expected a port-conflict OS error code in message, got os_code={os_code:?} \
             (message={:?}); stderr={stderr}",
            parsed.message
        ));
    }
    if let Some(addr) = expected_address {
        if !parsed.message.contains(addr) {
            return Err(format!(
                "{context}: expected conflicting address {addr:?} in message {:?}; stderr={stderr}",
                parsed.message
            ));
        }
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux"))]
enum ServeOutcome {
    Ready { child: Child, stderr: String },
    Exited { status: ExitStatus, stderr: String },
}

const AGENT_ENV_VARS: &[&str] = &[
    "AGENT_WECHAT_TOKEN",
    "AGENT_WECHAT_TOKEN_FILE",
    "AGENT_WECHAT_SERVER_CONFIG",
    "AGENT_WECHAT_DATA_DIR",
    "AGENT_WECHAT_COMPUTER_NAME",
    "AGENT_WECHAT_CONFIG",
    "AGENT_WECHAT_URL",
    "AGENT_WECHAT_SERVER",
];

#[cfg(any(windows, target_os = "linux"))]
fn strip_agent_env(command: &mut Command) {
    for variable in AGENT_ENV_VARS {
        command.env_remove(variable);
    }
}

fn strip_agent_env_std(command: &mut StdCommand) {
    for variable in AGENT_ENV_VARS {
        command.env_remove(variable);
    }
}

#[cfg(any(windows, target_os = "linux"))]
async fn kill_child(mut child: Child) {
    let _ = child.kill().await;
    let _ = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
}

#[cfg(any(windows, target_os = "linux"))]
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
    let write_res =
        tokio::time::timeout(Duration::from_secs(5), stdin.write_all(token.as_bytes())).await;
    match write_res {
        Ok(Ok(())) => {
            let shutdown_res = tokio::time::timeout(Duration::from_secs(5), stdin.shutdown()).await;
            match shutdown_res {
                Ok(Ok(())) => {}
                Ok(Err(err)) if err.kind() == std::io::ErrorKind::BrokenPipe => {}
                Ok(Err(err)) => {
                    kill_child(child).await;
                    panic!("failed closing wx serve stdin: {err}");
                }
                Err(_) => {
                    kill_child(child).await;
                    panic!("timed out closing wx serve stdin");
                }
            }
        }
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::BrokenPipe => {}
        Ok(Err(err)) => {
            kill_child(child).await;
            panic!("failed writing token to wx serve stdin: {err}");
        }
        Err(_) => {
            kill_child(child).await;
            panic!("timed out writing token to wx serve stdin");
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
                let status = match tokio::time::timeout(Duration::from_secs(10), child.wait()).await
                {
                    Ok(Ok(status)) => status,
                    Ok(Err(err)) => {
                        kill_child(child).await;
                        panic!("error waiting for wx serve exit: {err}; stderr={collected}");
                    }
                    Err(_) => {
                        kill_child(child).await;
                        panic!(
                            "wx serve closed stderr but did not exit within 10s; stderr={collected}"
                        );
                    }
                };
                return ServeOutcome::Exited {
                    status,
                    stderr: collected,
                };
            }
            Ok(Err(error)) => {
                kill_child(child).await;
                panic!("error reading wx serve stderr: {error}; stderr={collected}");
            }
            Err(_) => {
                kill_child(child).await;
                panic!("wx serve timed out; stderr={collected}");
            }
        }
    }
}

struct DaemonRun {
    status: Option<ExitStatus>,
    timed_out: bool,
    stdout: String,
    stderr: String,
}

fn wait_child_bounded(child: &mut std::process::Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Runs a `wx daemon` subcommand with stdout/stderr sent to regular files (not
/// pipes) and a bounded wait. A detached `wx serve` grandchild on Windows can
/// inherit pipe handles from `Command::output()` and block EOF indefinitely;
/// file redirection plus `try_wait()` ensures this helper can never hang.
fn run_wx_daemon_bounded(
    binary: &Path,
    root: &Path,
    data: &Path,
    local_port: u16,
    network: Option<(u16, &Path, &Path)>,
    subcommand: &[&str],
    timeout: Duration,
) -> DaemonRun {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let home = root.join("home");
    let config_home = home.join("config");
    let data_home = home.join("data-home");
    let runtime_dir = root.join("runtime");
    let io_dir = root.join("cmd-io");
    std::fs::create_dir_all(&config_home).unwrap();
    std::fs::create_dir_all(&data_home).unwrap();
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::create_dir_all(&io_dir).unwrap();

    let stdout_path = io_dir.join(format!("run-{seq}.stdout"));
    let stderr_path = io_dir.join(format!("run-{seq}.stderr"));
    let stdout_file = std::fs::File::create(&stdout_path).unwrap();
    let stderr_file = std::fs::File::create(&stderr_path).unwrap();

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
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file))
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", &config_home)
        .env("APPDATA", &config_home)
        .env("XDG_DATA_HOME", &data_home)
        .env("LOCALAPPDATA", &data_home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env_remove("DBUS_SESSION_BUS_ADDRESS");
    strip_agent_env_std(&mut command);

    let mut child = command.spawn().expect("failed to spawn wx daemon");
    let status = wait_child_bounded(&mut child, timeout);
    let timed_out = status.is_none();
    if timed_out {
        let _ = child.kill();
        let _ = wait_child_bounded(&mut child, Duration::from_secs(5));
    }
    let stdout = std::fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
    DaemonRun {
        status,
        timed_out,
        stdout,
        stderr,
    }
}

/// Last-resort cleanup if a test-started daemon ignored `wx daemon stop`:
/// verifies both creation timestamp and canonical executable before signalling.
fn force_stop_recorded_daemon(binary: &Path, record_path: &Path) {
    let Ok(bytes) = std::fs::read(record_path) else {
        return;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    let Some(pid) = value["pid"].as_u64().and_then(|p| u32::try_from(p).ok()) else {
        return;
    };
    let Some(start_ticks) = value["startTicks"].as_str() else {
        return;
    };
    let Ok(expected_exe) = std::fs::canonicalize(binary) else {
        return;
    };
    let Some((created, actual_exe)) = wechat_platform::process_identity(pid) else {
        return;
    };
    if created != start_ticks || actual_exe != expected_exe {
        return;
    }
    #[cfg(windows)]
    {
        if let Ok(mut killer) = StdCommand::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = wait_child_bounded(&mut killer, Duration::from_secs(5));
        }
    }
    #[cfg(unix)]
    {
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while wechat_platform::process_identity(pid).is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Ensures any daemon started under `data` is stopped cleanly (and force-killed
/// as a last resort) even if a test assertion panics.
struct DaemonGuard<'a> {
    binary: &'a Path,
    root: &'a Path,
    data: &'a Path,
    local_port: u16,
    cleaned: bool,
}

impl<'a> DaemonGuard<'a> {
    fn new(binary: &'a Path, root: &'a Path, data: &'a Path, local_port: u16) -> Self {
        Self {
            binary,
            root,
            data,
            local_port,
            cleaned: false,
        }
    }

    fn stop_now(&mut self) -> Option<String> {
        self.cleaned = true;
        let record_path = self.data.join("daemon").join("process.json");
        if !record_path.exists() {
            return None;
        }
        let stop = run_wx_daemon_bounded(
            self.binary,
            self.root,
            self.data,
            self.local_port,
            None,
            &["daemon", "stop", "--timeout", "10"],
            Duration::from_secs(20),
        );
        if stop.timed_out || !stop.status.is_some_and(|s| s.success()) {
            force_stop_recorded_daemon(self.binary, &record_path);
            return Some(format!(
                "cleanup `daemon stop` failed (timed_out={}, status={:?}): stdout={} stderr={}",
                stop.timed_out, stop.status, stop.stdout, stop.stderr
            ));
        }
        None
    }
}

impl Drop for DaemonGuard<'_> {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.stop_now();
        }
    }
}

/// Wildcard then loopback: desktop `hub::start` pre-check must reject
/// `127.0.0.1:P` when another listener already holds `0.0.0.0:P`.
#[cfg(any(windows, target_os = "linux"))]
#[tokio::test]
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
        hub::is_local_port_unavailable(&err),
        "desktop pre-check did not classify 0.0.0.0:{port} conflict as LocalPortUnavailable: {err:#}"
    );
    let io_err = err
        .chain()
        .find_map(|cause| cause.downcast_ref::<std::io::Error>());
    assert!(
        io_err.is_some_and(is_port_conflict_io_error),
        "desktop pre-check did not reject 0.0.0.0:{port} with a port-conflict OS error \
         (io_err={io_err:?}, raw_os_error={:?}); got error: {err:#}",
        io_err.and_then(std::io::Error::raw_os_error)
    );
}

#[test]
fn local_port_unavailable_does_not_match_arbitrary_error_text() {
    let text_only = anyhow::anyhow!("The local port is already in use");
    assert!(!hub::is_local_port_unavailable(&text_only));
}

/// Wildcard then loopback: `wx serve --listen 127.0.0.1:P` must fail when
/// another listener already holds `0.0.0.0:P`.
#[cfg(any(windows, target_os = "linux"))]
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
            let ctx = format!("wx serve --listen 127.0.0.1:{port} against 0.0.0.0:{port}");
            if let Err(reason) = validate_bind_conflict_cli_error(status, &stderr, None, &ctx) {
                panic!("{reason}");
            }
        }
    }
}

/// Loopback then wildcard: `wx serve --network-listen 0.0.0.0:P` must fail when
/// another program already holds `127.0.0.1:P` (otherwise clients connecting to
/// `https://127.0.0.1:P` reach the wrong program while the hub reports ready).
#[cfg(any(windows, target_os = "linux"))]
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
            let ctx = format!(
                "wx serve --network-listen 0.0.0.0:{net_port} against 127.0.0.1:{net_port}"
            );
            if let Err(reason) = validate_bind_conflict_cli_error(status, &stderr, None, &ctx) {
                panic!("{reason}");
            }
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
async fn verify_loopback_routing_against_shadow_wildcard(
    shadow_local: TcpListener,
    local_port: u16,
    token: &str,
) -> Option<String> {
    use std::sync::{atomic::AtomicUsize, Arc};

    if !cfg!(windows) {
        drop(shadow_local);
        return Some(format!(
            "0.0.0.0:{local_port} over 127.0.0.1:{local_port}: unexpectedly succeeded outside Windows"
        ));
    }
    shadow_local.set_nonblocking(true).unwrap();
    let shadow_listener = TokioTcpListener::from_std(shadow_local).unwrap();
    let shadow_hits = Arc::new(AtomicUsize::new(0));
    let shadow_task = tokio::spawn({
        let shadow_hits = Arc::clone(&shadow_hits);
        async move {
            while let Ok((mut stream, _)) = shadow_listener.accept().await {
                shadow_hits.fetch_add(1, Ordering::AcqRel);
                let mut buf = [0u8; 256];
                let _ = stream.read(&mut buf).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\nwrong-program")
                    .await;
            }
        }
    });

    let client = reqwest::Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let mut routing_err = None;
    for i in 0..20 {
        match client
            .get(format!("http://127.0.0.1:{local_port}/v1/status"))
            .bearer_auth(token)
            .header(reqwest::header::CONNECTION, "close")
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                let body = resp.text().await.unwrap_or_default();
                let is_hub = serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|v| v.get("serverId").and_then(Value::as_str).map(str::to_owned))
                    .is_some();
                if !is_hub {
                    routing_err = Some(format!(
                        "request {i} to 127.0.0.1:{local_port} did not reach wx serve: body={body:?}"
                    ));
                    break;
                }
            }
            Ok(resp) => {
                routing_err = Some(format!(
                    "request {i} to 127.0.0.1:{local_port} returned {}",
                    resp.status()
                ));
                break;
            }
            Err(err) => {
                routing_err = Some(format!(
                    "request {i} to 127.0.0.1:{local_port} failed: {err}"
                ));
                break;
            }
        }
    }
    shadow_task.abort();
    let hits = shadow_hits.load(Ordering::Acquire);
    if routing_err.is_none() && hits != 0 {
        routing_err = Some(format!(
            "later 0.0.0.0:{local_port} listener received {hits} loopback connections"
        ));
    }
    routing_err
}

/// Hub binds first, then another socket tries to co-bind the hub's ports:
/// - `127.0.0.1:net_port` over `0.0.0.0:net_port` and `127.0.0.1:local_port`
///   over `127.0.0.1:local_port` must fail with a port-conflict OS error.
/// - `0.0.0.0:local_port` over `127.0.0.1:local_port` fails on Linux; on
///   Windows for the same user, Winsock allows a later non-exclusive wildcard
///   bind for other interfaces while routing every connection to
///   `127.0.0.1:local_port` strictly to our exclusive loopback listener.
#[cfg(any(windows, target_os = "linux"))]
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

    let describe = |res: &std::io::Result<TcpListener>| match res {
        Ok(sock) => format!("Ok({:?})", sock.local_addr()),
        Err(err) => format!(
            "Err(kind={:?}, raw_os_error={:?}, msg={err})",
            err.kind(),
            err.raw_os_error()
        ),
    };

    let hijack_network = TcpListener::bind((Ipv4Addr::LOCALHOST, net_port));
    let hijack_desc = describe(&hijack_network);
    let hijack_rejected = hijack_network
        .as_ref()
        .is_err_and(is_port_conflict_io_error);
    drop(hijack_network);

    let same_local = TcpListener::bind((Ipv4Addr::LOCALHOST, local_port));
    let same_local_desc = describe(&same_local);
    let same_local_rejected = same_local.as_ref().is_err_and(is_port_conflict_io_error);
    drop(same_local);

    let shadow_error = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, local_port)) {
        Err(err) if is_port_conflict_io_error(&err) => None,
        Err(err) => Some(format!(
            "0.0.0.0:{local_port} over 127.0.0.1:{local_port}: unexpected error \
             (kind={:?}, raw_os_error={:?}, msg={err})",
            err.kind(),
            err.raw_os_error()
        )),
        Ok(shadow_local) => {
            verify_loopback_routing_against_shadow_wildcard(
                shadow_local,
                local_port,
                token.as_str(),
            )
            .await
        }
    };

    kill_child(child).await;

    assert!(
        hijack_rejected && same_local_rejected && shadow_error.is_none(),
        "live wx serve listener protection failed \
         (127.0.0.1:{net_port} over 0.0.0.0:{net_port}: {hijack_desc}; \
         127.0.0.1:{local_port} over 127.0.0.1:{local_port}: {same_local_desc}; \
         0.0.0.0:{local_port} over 127.0.0.1:{local_port}: {shadow_error:?}); stderr={stderr}"
    );
}

#[cfg(any(windows, target_os = "linux"))]
struct DaemonConflictCase<'a> {
    data: &'a Path,
    local_port: u16,
    network: Option<(u16, &'a Path, &'a Path)>,
    subcommand: &'a [&'a str],
    occupied: TcpListener,
    expected_address: Option<String>,
    label: String,
}

#[cfg(any(windows, target_os = "linux"))]
fn check_daemon_conflict(
    binary: &Path,
    root: &Path,
    case: DaemonConflictCase<'_>,
) -> Option<String> {
    // Declare guard before holding `occupied` so unwinding always drops
    // `occupied` before stopping any daemon started during the case.
    let mut guard = DaemonGuard::new(binary, root, case.data, case.local_port);
    let occupied = case.occupied;
    let run = run_wx_daemon_bounded(
        binary,
        root,
        case.data,
        case.local_port,
        case.network,
        case.subcommand,
        Duration::from_secs(35),
    );
    drop(occupied);
    let stop_note = guard
        .stop_now()
        .map(|note| format!("; {note}"))
        .unwrap_or_default();

    if run.timed_out {
        return Some(format!(
            "{} timed out after 35s: stdout={} stderr={}{stop_note}",
            case.label, run.stdout, run.stderr
        ));
    }
    let status = run.status.expect("non-timed-out run must have status");
    if status.success() {
        return Some(format!(
            "{} unexpectedly succeeded ({status}): stdout={} stderr={}{stop_note}",
            case.label, run.stdout, run.stderr
        ));
    }
    if let Err(reason) = validate_bind_conflict_cli_error(
        status,
        &run.stderr,
        case.expected_address.as_deref(),
        &case.label,
    ) {
        return Some(format!("{reason}{stop_note}"));
    }
    None
}

/// Service port check (`wx daemon restart` -> `service::check_ports_free`) and
/// daemon start pre-check (`wx daemon start` -> `daemon::start_locked`) must
/// reject cross-address conflicts in both orders.
#[cfg(any(windows, target_os = "linux"))]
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
            expected_address: Some(format!("127.0.0.1:{port_a}")),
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
            expected_address: Some(format!("0.0.0.0:{net_port_b}")),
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
            expected_address: None,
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
