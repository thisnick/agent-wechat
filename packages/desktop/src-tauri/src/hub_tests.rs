use super::*;
use std::{
    collections::HashSet,
    net::{Ipv4Addr, TcpListener},
    sync::{Mutex, OnceLock},
};

/// Disjoint from the default Linux (32768..=60999), macOS, and Windows
/// (49152..=65535) ephemeral ranges and above `Config::validate`'s 1024
/// floor (and away from defaults 6174/6175), so concurrent `127.0.0.1:0`
/// listeners and outbound sockets cannot reclaim a reserved test port.
const TEST_PORT_START: u16 = 16_384;
const TEST_PORT_END: u16 = 32_768;
const TEST_PORT_COUNT: u16 = TEST_PORT_END - TEST_PORT_START;

struct TestPortAllocator {
    next_offset: u16,
    used: HashSet<u16>,
}

impl TestPortAllocator {
    fn new() -> Self {
        let offset = (rand::rngs::OsRng.next_u32() % u32::from(TEST_PORT_COUNT)) as u16;
        Self::starting_at(TEST_PORT_START + offset)
    }

    fn starting_at(port: u16) -> Self {
        Self {
            next_offset: port.saturating_sub(TEST_PORT_START) % TEST_PORT_COUNT,
            used: HashSet::new(),
        }
    }

    fn reserve(&mut self) -> u16 {
        self.reserve_with(port_available)
    }

    fn reserve_with(&mut self, mut available: impl FnMut(u16) -> bool) -> u16 {
        for _ in 0..TEST_PORT_COUNT {
            let candidate = TEST_PORT_START + self.next_offset;
            self.next_offset = (self.next_offset + 1) % TEST_PORT_COUNT;
            if self.used.contains(&candidate) {
                continue;
            }
            if available(candidate) {
                self.used.insert(candidate);
                return candidate;
            }
        }
        panic!("no free test port left in {TEST_PORT_START}..{TEST_PORT_END}");
    }
}

/// Probes both `127.0.0.1` and `0.0.0.0` sequentially because Windows allows
/// a wildcard listener and a loopback listener on the same port to coexist
/// under default socket options (`SO_EXCLUSIVEADDRUSE` unset).
fn port_available(port: u16) -> bool {
    let Ok(local) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)) else {
        return false;
    };
    drop(local);
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_ok()
}

pub(super) fn reserve_port() -> u16 {
    static ALLOCATOR: OnceLock<Mutex<TestPortAllocator>> = OnceLock::new();
    let mut allocator = ALLOCATOR
        .get_or_init(|| Mutex::new(TestPortAllocator::new()))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    allocator.reserve()
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_local_start_clears_the_shutdown_pid() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let binary = directory.path().join("wx");
    std::fs::write(&binary, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let data = directory.path().join("hub");
    let config = Config {
        local_port: test_port(),
        ..Config::default()
    };
    let pid = AtomicU32::new(0);
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            result = start(&config, &data, directory.path(), fresh_key(), &pid) => {
                panic!("startup finished before cancellation: {:?}", result.err());
            }
            _ = async {
                while pid.load(Ordering::Acquire) == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            } => {}
        }
    })
    .await
    .expect("the fixture child did not start");
    assert_eq!(pid.load(Ordering::Acquire), 0);
}

#[tokio::test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
async fn private_pipe_tls_shutdown_and_independent_client_keys() {
    let binary = PathBuf::from(std::env::var_os("WX_BINARY").expect("WX_BINARY is required"));
    let binaries = binary.parent().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path().join("hub");
    let config = Config {
        local_port: test_port(),
        network_port: test_port(),
        network_enabled: true,
        ..Config::default()
    };
    assert_ne!(config.local_port, config.network_port);
    let original_key = fresh_key();
    let mut hub = start(
        &config,
        &data,
        binaries,
        Zeroizing::new(original_key.to_string()),
        &AtomicU32::new(0),
    )
    .await
    .unwrap();
    assert!(!data.join("api-token").exists());
    assert!(data.join("storage-key").is_file());
    let certificate = std::fs::read_to_string(data.join("network/certificate.pem")).unwrap();
    let secure = Connection {
        endpoint: format!("https://127.0.0.1:{}", config.network_port),
        certificate: Some(certificate),
        ..hub.connection.clone()
    };
    assert_eq!(
        identity(&secure, &original_key).await.unwrap()["serverId"],
        hub.identity["serverId"]
    );
    let mut client = Command::new(&binary)
        .args(["--json", "--server", &secure.endpoint, "--ca-cert-file"])
        .arg(data.join("network/certificate.pem"))
        .args(["--token-stdin", "status"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = client.stdin.take().unwrap();
    input.write_all(original_key.as_bytes()).await.unwrap();
    input.shutdown().await.unwrap();
    drop(input);
    let output = client.wait_with_output().await.unwrap();
    assert!(output.status.success(), "Client pipe authentication failed");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["serverId"],
        hub.identity["serverId"]
    );
    let untrusted = Connection {
        certificate: None,
        ..secure.clone()
    };
    assert!(identity(&untrusted, &original_key).await.is_err());
    let issue = http(&secure)
        .unwrap()
        .post(format!("{}/v1/tokens", secure.endpoint))
        .bearer_auth(original_key.as_str())
        .json(&json!({"name":"fixture","accounts":["*"],"scopes":["read"]}))
        .send()
        .await
        .unwrap();
    assert!(issue.status().is_success());
    let issued: Value = issue.json().await.unwrap();
    let client_key = issued["token"].as_str().unwrap();
    assert!(identity(&secure, client_key).await.is_ok());
    let before = std::fs::read(data.join("storage-key")).unwrap();
    stop(&mut hub).await.unwrap();
    let replacement = fresh_key();
    let mut restarted = start(&config, &data, binaries, replacement, &AtomicU32::new(0))
        .await
        .unwrap();
    assert!(identity(&secure, &original_key).await.is_err());
    assert!(identity(&secure, client_key).await.is_ok());
    assert_eq!(std::fs::read(data.join("storage-key")).unwrap(), before);
    stop(&mut restarted).await.unwrap();
}
#[tokio::test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
async fn leftover_hub_is_stopped_only_when_it_uses_this_data_and_key() {
    let binary = PathBuf::from(std::env::var_os("WX_BINARY").expect("WX_BINARY is required"));
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path().join("hub");
    let other = directory.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let config = Config {
        local_port: test_port(),
        ..Config::default()
    };
    assert_ne!(config.local_port, config.network_port);
    let key = fresh_key();
    let pid = AtomicU32::new(0);
    let mut hub = start(
        &config,
        &data,
        binary.parent().unwrap(),
        Zeroizing::new(key.to_string()),
        &pid,
    )
    .await
    .unwrap();
    assert_eq!(Some(pid.load(Ordering::Acquire)), hub.child.id());
    // A hub using another data folder, or refusing this key, is not this app's.
    assert!(leftover(&config, &other, &key).await.is_none());
    assert!(leftover(&config, &data, &fresh_key()).await.is_none());
    assert!(stop_leftover(&config, &other, &key).await.is_err());
    assert!(hub.child.try_wait().unwrap().is_none());
    assert!(leftover(&config, &data, &key).await.is_some());
    stop_leftover(&config, &data, &key).await.unwrap();
    assert!(hub.child.try_wait().unwrap().is_some());
    assert!(std::net::TcpListener::bind(("127.0.0.1", config.local_port)).is_ok());
}
#[test]
fn stderr_sanitization_returns_the_json_error_or_last_clean_line() {
    assert_eq!(sanitize_stderr_line(""), None);
    assert_eq!(sanitize_stderr_line("\n  \n"), None);
    assert_eq!(
        sanitize_stderr_line("first line\n\x1b[31mfatal: db locked\x1b[0m\x07\n\x07\x1b[0m\n"),
        Some("fatal: db locked".into())
    );
    let long = "a".repeat(300);
    assert_eq!(sanitize_stderr_line(&long).unwrap().len(), 200);
    let ready = json!({"state":"ready","listen":"127.0.0.1:1","serverId":"synthetic"});
    let error = json!({"error":{
        "code":"operation_failed",
        "message":"cannot open /hub/registry.sqlite: \u{1b}[31mmissing log\u{1b}[0m;\nfiles preserved",
        "next":["wx daemon doctor"],
        "report":"wx feedback --json",
        "retryable":false,
    }});
    assert_eq!(
        sanitize_stderr_line(&format!("{ready}\n{error}\n")).unwrap(),
        "cannot open /hub/registry.sqlite: missing log; files preserved"
    );
    // Output from before the hub was ready does not explain a later kill.
    assert_eq!(
        sanitize_stderr_line(&format!("startup warning\n{ready}\n\n")),
        None
    );
    assert_eq!(
        sanitize_stderr_line(&format!("{ready}\npanic: out of memory\n")).unwrap(),
        "panic: out of memory"
    );
    let long = json!({"error":{"message":"a".repeat(900)}});
    assert_eq!(sanitize_stderr_line(&long.to_string()).unwrap().len(), 500);
    // The tail can start part-way through a long line.
    assert_eq!(
        sanitize_stderr_line("ed files preserved\",\"retryable\":false}}\n").unwrap(),
        "ed files preserved\",\"retryable\":false}}"
    );
}

#[cfg(unix)]
#[test]
fn clean_exit_distinguishes_sigterm_and_zero_from_crash_signals() {
    use std::os::unix::process::ExitStatusExt;
    assert!(is_clean_exit(Some(std::process::ExitStatus::from_raw(0))));
    assert!(is_clean_exit(Some(std::process::ExitStatus::from_raw(
        libc::SIGTERM
    ))));
    assert!(is_clean_exit(Some(std::process::ExitStatus::from_raw(
        libc::SIGINT
    ))));
    assert!(!is_clean_exit(Some(std::process::ExitStatus::from_raw(
        libc::SIGKILL
    ))));
    assert!(!is_clean_exit(Some(std::process::ExitStatus::from_raw(
        1 << 8
    ))));
    let reason = format_exit_reason(
        Some(std::process::ExitStatus::from_raw(libc::SIGKILL)),
        "panic: out of memory\n",
    );
    assert!(reason.contains("signal 9"));
    assert!(reason.contains("panic: out of memory"));
}

struct FailingWriter {
    kind: std::io::ErrorKind,
    on_shutdown: bool,
}

impl tokio::io::AsyncWrite for FailingWriter {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if self.on_shutdown {
            std::task::Poll::Ready(Ok(buf.len()))
        } else {
            std::task::Poll::Ready(Err(std::io::Error::new(
                self.kind,
                "synthetic pipe failure",
            )))
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.on_shutdown {
            std::task::Poll::Ready(Err(std::io::Error::new(
                self.kind,
                "synthetic pipe shutdown failure",
            )))
        } else {
            std::task::Poll::Ready(Ok(()))
        }
    }
}

fn spawn_test_shell(unix_script: &str, windows_script: &str) -> Child {
    let mut command = {
        #[cfg(unix)]
        {
            let _ = windows_script;
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", unix_script]);
            cmd
        }
        #[cfg(windows)]
        {
            let _ = unix_script;
            let mut cmd = Command::new("cmd");
            cmd.args(["/D", "/C", windows_script]);
            cmd
        }
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn start_reports_stderr_when_child_exits_before_key_write() {
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};

    let directory = tempfile::tempdir().unwrap();
    let fifo = directory.path().join("child-exit.fifo");
    let fifo_c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);

    let binary = directory.path().join("wx");
    std::fs::write(
        &binary,
        format!(
            "#!/bin/sh\nexec <&-\nexec 3>'{}'\necho 'profile lock busy' >&2\nexit 1\n",
            fifo.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let local_port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = Config {
        local_port,
        ..Config::default()
    };
    let data = directory.path().join("hub");
    let key = fresh_key();
    let pid = AtomicU32::new(0);
    let fifo_for_hook = fifo.clone();

    let err = tokio::time::timeout(
        Duration::from_secs(5),
        start_with_before_key_write(
            &config,
            &data,
            directory.path(),
            Zeroizing::new(key.to_string()),
            &pid,
            || async move {
                tokio::task::spawn_blocking(move || std::fs::read(&fifo_for_hook))
                    .await
                    .unwrap()
                    .unwrap();
            },
        ),
    )
    .await
    .expect("startup timed out")
    .err()
    .expect("startup should fail");

    let message = err.to_string();
    assert!(
        message.contains("The local hub stopped during startup"),
        "{message}"
    );
    assert!(message.contains("profile lock busy"), "{message}");
    assert!(!message.contains(key.as_str()));
    assert_eq!(pid.load(Ordering::Acquire), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn write_hub_key_stops_alive_child_and_clears_pid_on_pipe_error() {
    let mut child = spawn_test_shell("exec <&-; printf closed; exec /bin/sleep 30", "");
    let child_pid = child.id().unwrap();
    let pid = AtomicU32::new(child_pid);
    let mut starting_pid = StartingPid(Some((&pid, child_pid)));
    let stderr_tail = spawn_stderr_collector(child.stderr.take());
    let input = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut marker = [0u8; 6];
    tokio::time::timeout(Duration::from_secs(5), stdout.read_exact(&mut marker))
        .await
        .expect("child did not close stdin in time")
        .unwrap();
    assert_eq!(&marker, b"closed");

    let key = fresh_key();
    // Exceed the OS pipe buffer so a concurrent test thread's brief
    // fork-to-exec window inheriting the read end before O_CLOEXEC cannot
    // absorb the write into kernel buffers instead of raising BrokenPipe.
    let mut payload = String::with_capacity(key.len() + 512 * 1024);
    payload.push_str(&key);
    payload.extend(std::iter::repeat_n('a', 512 * 1024));
    let err = write_hub_key(
        input,
        &payload,
        &mut child,
        &mut starting_pid,
        stderr_tail,
        Duration::from_millis(50),
    )
    .await
    .unwrap_err();

    assert_eq!(
        err.downcast_ref::<std::io::Error>()
            .map(std::io::Error::kind),
        Some(std::io::ErrorKind::BrokenPipe)
    );
    assert!(!err.to_string().contains(key.as_str()));
    assert_eq!(pid.load(Ordering::Acquire), 0);
    assert!(child.try_wait().unwrap().is_some());
    assert!(wechat_platform::process_identity(child_pid).is_none());
}

#[tokio::test]
async fn write_hub_key_handles_non_broken_pipe_errors_for_exited_and_alive_children() {
    let key = fresh_key();

    // Exited child: a non-BrokenPipe write or shutdown error (such as on
    // Windows) still reports the hub's stderr diagnostic once it exits.
    for (kind, on_shutdown) in [
        (std::io::ErrorKind::NotConnected, false),
        (std::io::ErrorKind::ConnectionReset, true),
    ] {
        let mut exited = spawn_test_shell(
            "echo 'profile lock busy' >&2; exit 1",
            "echo profile lock busy>&2& exit /B 1",
        );
        let exited_pid = exited.id().unwrap();
        let pid = AtomicU32::new(exited_pid);
        let mut starting_pid = StartingPid(Some((&pid, exited_pid)));
        let stderr_tail = spawn_stderr_collector(exited.stderr.take());
        let mut stdout = exited.stdout.take().unwrap();
        let mut drain = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stdout.read_to_end(&mut drain))
            .await
            .expect("exited child did not close stdout in time")
            .unwrap();

        let err = write_hub_key(
            FailingWriter { kind, on_shutdown },
            &key,
            &mut exited,
            &mut starting_pid,
            stderr_tail,
            KEY_WRITE_EXIT_WAIT,
        )
        .await
        .unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains("The local hub stopped during startup"),
            "{message}"
        );
        assert!(message.contains("profile lock busy"), "{message}");
        assert!(!message.contains(key.as_str()));
        assert_eq!(pid.load(Ordering::Acquire), 0);
    }

    // Alive child: after the bounded wait expires, stop the child, clear
    // the starting PID, and return the original write error.
    let mut alive = spawn_test_shell("printf ready; read _", "echo ready& set /p _=");
    let _keep_stdin = alive.stdin.take();
    let alive_pid = alive.id().unwrap();
    let pid = AtomicU32::new(alive_pid);
    let mut starting_pid = StartingPid(Some((&pid, alive_pid)));
    let stderr_tail = spawn_stderr_collector(alive.stderr.take());
    let mut stdout = alive.stdout.take().unwrap();
    let mut ready = [0u8; 5];
    tokio::time::timeout(Duration::from_secs(5), stdout.read_exact(&mut ready))
        .await
        .expect("alive child did not signal readiness in time")
        .unwrap();
    assert_eq!(&ready, b"ready");

    let err = write_hub_key(
        FailingWriter {
            kind: std::io::ErrorKind::NotConnected,
            on_shutdown: false,
        },
        &key,
        &mut alive,
        &mut starting_pid,
        stderr_tail,
        Duration::from_millis(50),
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.downcast_ref::<std::io::Error>()
            .map(std::io::Error::kind),
        Some(std::io::ErrorKind::NotConnected)
    );
    assert!(!err.to_string().contains(key.as_str()));
    assert_eq!(pid.load(Ordering::Acquire), 0);
    assert!(alive.try_wait().unwrap().is_some());
}

#[tokio::test]
async fn occupied_listener_is_never_adopted() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        local_port: listener.local_addr().unwrap().port(),
        ..Config::default()
    };
    assert!(start(
        &config,
        directory.path(),
        directory.path(),
        fresh_key(),
        &AtomicU32::new(0)
    )
    .await
    .is_err());
    assert!(listener.local_addr().is_ok());
}

#[test]
fn test_port_reservations_are_unique_across_concurrent_threads() {
    let defaults = Config::default();
    let handles: Vec<_> = (0..8)
        .map(|_| std::thread::spawn(|| (0..16).map(|_| test_port()).collect::<Vec<u16>>()))
        .collect();
    let mut seen = HashSet::new();
    for handle in handles {
        for port in handle.join().unwrap() {
            assert!(port >= 1024);
            assert_ne!(port, defaults.local_port);
            assert_ne!(port, defaults.network_port);
            assert!(seen.insert(port), "duplicate test port reserved: {port}");
        }
    }
    assert_eq!(seen.len(), 128);
}

#[test]
fn port_available_rejects_occupied_loopback_and_wildcard_listeners() {
    let port = test_port();
    assert!(port_available(port));
    let local = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    assert!(!port_available(port));
    drop(local);
    let wildcard = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).unwrap();
    assert!(!port_available(port));
    drop(wildcard);
    assert!(port_available(port));
}

#[test]
fn test_port_allocator_wraps_skips_busy_and_never_repeats_ports() {
    let mut allocator = TestPortAllocator::starting_at(TEST_PORT_END - 1);
    let picked: Vec<u16> = (0..3).map(|_| allocator.reserve_with(|_| true)).collect();
    assert_eq!(
        picked,
        vec![TEST_PORT_END - 1, TEST_PORT_START, TEST_PORT_START + 1]
    );
    let skipped = allocator.reserve_with(|port| port != TEST_PORT_START + 2);
    assert_eq!(skipped, TEST_PORT_START + 3);
    // Rewinding past previously issued ports must skip them even when free.
    allocator.next_offset = 0;
    assert_eq!(allocator.reserve_with(|_| true), TEST_PORT_START + 2);
}
