use rand::RngCore;
use serde_json::Value;
use std::{
    collections::HashSet,
    io::Read,
    io::Write,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc, Mutex, OnceLock,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Disjoint from default hub ports (6174/6175), other desktop test ranges
/// (10000..16000 and 16384..32768), and OS ephemeral ranges.
const TEST_PORT_START: u16 = 9_000;
const TEST_PORT_END: u16 = 9_999;
const TEST_PORT_COUNT: u16 = TEST_PORT_END - TEST_PORT_START;

// Exceeds `wx daemon restart --timeout 15`'s internal stop (3s status + 15s
// stop) plus `start_locked` (20s readiness + 5s cleanup) bounds so `wx` always
// finishes its own child cleanup before the test forcibly terminates it.
const CHILD_EXIT_TIMEOUT: Duration = Duration::from_secs(60);
const PIPE_EOF_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_TIMEOUT: Duration = Duration::from_secs(20);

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

struct PortPool {
    next_offset: u16,
    used: HashSet<u16>,
}

impl PortPool {
    fn new() -> Self {
        let offset = (rand::rngs::OsRng.next_u32() % u32::from(TEST_PORT_COUNT)) as u16;
        Self {
            next_offset: offset,
            used: HashSet::new(),
        }
    }

    fn reserve(&mut self) -> u16 {
        for _ in 0..TEST_PORT_COUNT {
            let candidate = TEST_PORT_START + self.next_offset;
            self.next_offset = (self.next_offset + 1) % TEST_PORT_COUNT;
            if !self.used.contains(&candidate) && port_is_free(candidate) {
                self.used.insert(candidate);
                return candidate;
            }
        }
        panic!("unable to reserve a free port in {TEST_PORT_START}..{TEST_PORT_END}");
    }
}

fn port_is_free(port: u16) -> bool {
    let Ok(local) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)) else {
        return false;
    };
    drop(local);
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_ok()
}

fn reserve_port() -> u16 {
    static POOL: OnceLock<Mutex<PortPool>> = OnceLock::new();
    let mut pool = POOL
        .get_or_init(|| Mutex::new(PortPool::new()))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    pool.reserve()
}

fn wx_binary() -> PathBuf {
    PathBuf::from(std::env::var_os("WX_BINARY").expect("WX_BINARY is required"))
}

fn strip_agent_env(command: &mut Command) {
    for variable in AGENT_ENV_VARS {
        command.env_remove(variable);
    }
}

fn init_daemon_data_dir(data: &Path) -> PathBuf {
    wechat_platform::private_dir(data).expect("create private daemon data dir");
    let server_config = data.join("server.toml");
    if !server_config.exists() {
        let mut file = wechat_platform::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&server_config)
            .expect("create private server.toml");
        file.write_all(b"schemaVersion = 1\n")
            .expect("write server.toml");
    }
    server_config
}

fn build_wx_daemon_command(
    binary: &Path,
    data: &Path,
    server_config: &Path,
    port: u16,
    subcommand: &[&str],
) -> Command {
    let mut command = Command::new(binary);
    command
        .arg("--json")
        .arg("--data-dir")
        .arg(data)
        .arg("--server-config")
        .arg(server_config)
        .arg("--listen")
        .arg(format!("127.0.0.1:{port}"))
        .args(subcommand);
    strip_agent_env(&mut command);
    command
}

fn read_recorded_process(data: &Path) -> Option<(u32, String, PathBuf)> {
    let bytes = std::fs::read(data.join("daemon").join("process.json")).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let pid = u32::try_from(value.get("pid")?.as_u64()?).ok()?;
    let start_ticks = value.get("startTicks")?.as_str()?.to_owned();
    let executable = PathBuf::from(value.get("executable")?.as_str()?);
    Some((pid, start_ticks, executable))
}

fn process_matches(pid: u32, start_ticks: &str, executable: &Path) -> bool {
    wechat_platform::process_identity(pid).is_some_and(|(actual_ticks, actual_exe)| {
        actual_ticks == start_ticks && actual_exe == executable
    })
}

fn force_kill_pid(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        if let Ok(mut child) = Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct FileCommandResult {
    status: Option<ExitStatus>,
    timed_out: bool,
    stdout: String,
    stderr: String,
}

/// Runs `wx` with file-backed stdout/stderr and a strict bounded wait so
/// setup and cleanup steps cannot hang even if a detached child inherits pipes.
fn run_wx_to_files_bounded(
    binary: &Path,
    log_root: &Path,
    data: &Path,
    server_config: &Path,
    port: u16,
    subcommand: &[&str],
    timeout: Duration,
) -> FileCommandResult {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let stdout_path = log_root.join(format!("wx-file-{seq}.stdout"));
    let stderr_path = log_root.join(format!("wx-file-{seq}.stderr"));
    let stdout_file = std::fs::File::create(&stdout_path).expect("create stdout capture file");
    let stderr_file = std::fs::File::create(&stderr_path).expect("create stderr capture file");

    let mut command = build_wx_daemon_command(binary, data, server_config, port, subcommand);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));

    let mut child = command.spawn().expect("spawn file-backed wx command");
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().expect("poll file-backed wx command") {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let stdout = std::fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
    let _ = std::fs::remove_file(&stdout_path);
    let _ = std::fs::remove_file(&stderr_path);
    FileCommandResult {
        timed_out: status.is_none(),
        status,
        stdout,
        stderr,
    }
}

struct DaemonGuard {
    binary: PathBuf,
    log_root: PathBuf,
    data: PathBuf,
    server_config: PathBuf,
    port: u16,
    stopped: bool,
}

impl DaemonGuard {
    fn new(binary: &Path, log_root: &Path, data: &Path, server_config: &Path, port: u16) -> Self {
        Self {
            binary: binary.to_owned(),
            log_root: log_root.to_owned(),
            data: data.to_owned(),
            server_config: server_config.to_owned(),
            port,
            stopped: false,
        }
    }

    fn stop_now(&mut self) -> Option<String> {
        if self.stopped {
            return None;
        }
        self.stopped = true;
        let recorded = read_recorded_process(&self.data);
        let mut notes = Vec::new();
        if recorded.is_some() {
            let stop = run_wx_to_files_bounded(
                &self.binary,
                &self.log_root,
                &self.data,
                &self.server_config,
                self.port,
                &["daemon", "stop", "--timeout", "10"],
                STOP_TIMEOUT,
            );
            if stop.timed_out {
                notes.push("wx daemon stop timed out".to_owned());
            } else if !stop.status.is_some_and(|s| s.success()) {
                notes.push(format!(
                    "wx daemon stop failed ({:?}): stderr={}",
                    stop.status,
                    stop.stderr.trim()
                ));
            }
        }
        if let Some((pid, start_ticks, executable)) = recorded {
            if process_matches(pid, &start_ticks, &executable) {
                force_kill_pid(pid);
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline && process_matches(pid, &start_ticks, &executable) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                notes.push(format!("force-killed lingering daemon pid {pid}"));
            }
        }
        (!notes.is_empty()).then(|| notes.join("; "))
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.stop_now();
    }
}

struct PipeReader {
    rx: mpsc::Receiver<std::io::Result<Vec<u8>>>,
    handle: Option<JoinHandle<()>>,
    captured: Option<std::io::Result<Vec<u8>>>,
}

impl PipeReader {
    fn spawn<R: Read + Send + 'static>(mut reader: R) -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        let handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let res = reader.read_to_end(&mut buf).map(|_| buf);
            let _ = tx.send(res);
        });
        Self {
            rx,
            handle: Some(handle),
            captured: None,
        }
    }

    fn wait_until(&mut self, deadline: Instant) -> bool {
        if self.captured.is_some() {
            return true;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match self.rx.recv_timeout(remaining) {
            Ok(result) => {
                self.captured = Some(result);
                if let Some(handle) = self.handle.take() {
                    let _ = handle.join();
                }
                true
            }
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.captured = Some(Err(std::io::Error::other("pipe reader thread exited")));
                if let Some(handle) = self.handle.take() {
                    let _ = handle.join();
                }
                true
            }
        }
    }

    fn text_lossy(&self) -> String {
        match &self.captured {
            Some(Ok(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
            Some(Err(err)) => format!("<read error: {err}>"),
            None => "<pipe still open>".to_owned(),
        }
    }
}

struct PipedDaemonResult {
    status: Option<ExitStatus>,
    child_elapsed: Duration,
    stdout_eof_before_stop: bool,
    stderr_eof_before_stop: bool,
    stdout: PipeReader,
    stderr: PipeReader,
}

fn run_wx_daemon_piped(
    binary: &Path,
    data: &Path,
    server_config: &Path,
    port: u16,
    subcommand: &[&str],
) -> PipedDaemonResult {
    let mut command = build_wx_daemon_command(binary, data, server_config, port, subcommand);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let started = Instant::now();
    let mut child = command.spawn().expect("spawn piped wx daemon command");
    let mut stdout = PipeReader::spawn(child.stdout.take().expect("piped stdout"));
    let mut stderr = PipeReader::spawn(child.stderr.take().expect("piped stderr"));

    let exit_deadline = started + CHILD_EXIT_TIMEOUT;
    let status = loop {
        match child.try_wait().expect("poll piped wx daemon command") {
            Some(status) => break Some(status),
            None if Instant::now() >= exit_deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let child_elapsed = started.elapsed();

    let eof_deadline = Instant::now() + PIPE_EOF_TIMEOUT;
    let stdout_eof_before_stop = stdout.wait_until(eof_deadline);
    let stderr_eof_before_stop = stderr.wait_until(eof_deadline);

    PipedDaemonResult {
        status,
        child_elapsed,
        stdout_eof_before_stop,
        stderr_eof_before_stop,
        stdout,
        stderr,
    }
}

fn assert_piped_daemon_closed_pipes_and_started(
    label: &str,
    mut result: PipedDaemonResult,
    guard: &mut DaemonGuard,
    data: &Path,
    previous_generation: Option<&str>,
) {
    if !result.stdout_eof_before_stop || !result.stderr_eof_before_stop {
        // Stop the background daemon first so any inherited pipe handles close
        // cleanly and the captured output written before the hang is readable.
        let stop_note = guard.stop_now();
        let after_stop_deadline = Instant::now() + PIPE_EOF_TIMEOUT;
        let stdout_closed_after_stop = result.stdout.wait_until(after_stop_deadline);
        let stderr_closed_after_stop = result.stderr.wait_until(after_stop_deadline);
        panic!(
            "{label}: captured output pipes did not reach EOF within {}s after wx daemon exited \
             (status={:?}, child_elapsed={:?}, stdout_eof_before_stop={}, \
             stderr_eof_before_stop={}, stdout_closed_after_daemon_stop={}, \
             stderr_closed_after_daemon_stop={}, stop_note={stop_note:?}); \
             stdout={:?} stderr={:?}",
            PIPE_EOF_TIMEOUT.as_secs(),
            result.status,
            result.child_elapsed,
            result.stdout_eof_before_stop,
            result.stderr_eof_before_stop,
            stdout_closed_after_stop,
            stderr_closed_after_stop,
            result.stdout.text_lossy(),
            result.stderr.text_lossy(),
        );
    }

    let stdout_text = result.stdout.text_lossy();
    let stderr_text = result.stderr.text_lossy();
    let status = result.status.unwrap_or_else(|| {
        let stop_note = guard.stop_now();
        panic!(
            "{label}: wx daemon did not exit within {}s (stop_note={stop_note:?}); \
             stdout={stdout_text:?} stderr={stderr_text:?}",
            CHILD_EXIT_TIMEOUT.as_secs()
        );
    });
    assert!(
        status.success(),
        "{label}: expected exit 0, got {status}; stdout={stdout_text:?} stderr={stderr_text:?}"
    );

    let parsed: Value = serde_json::from_str(&stdout_text).unwrap_or_else(|err| {
        panic!(
            "{label}: expected JSON status on stdout ({err}); \
             stdout={stdout_text:?} stderr={stderr_text:?}"
        );
    });
    assert_eq!(
        parsed.get("state").and_then(Value::as_str),
        Some("ready"),
        "{label}: expected state=\"ready\", got {parsed}"
    );
    let pid = parsed
        .get("pid")
        .and_then(Value::as_u64)
        .filter(|&pid| pid > 0)
        .unwrap_or_else(|| panic!("{label}: expected nonzero pid in {parsed}"));
    let generation = parsed
        .get("ownershipGeneration")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| panic!("{label}: expected ownershipGeneration in {parsed}"));
    if let Some(old_generation) = previous_generation {
        assert_ne!(
            generation, old_generation,
            "{label}: expected wx daemon restart to launch a new daemon generation \
             (still {old_generation})"
        );
    }

    // Confirm EOF happened while the background `wx serve` process remained alive.
    let (recorded_pid, start_ticks, executable) =
        read_recorded_process(data).unwrap_or_else(|| {
            panic!("{label}: missing daemon/process.json after successful startup");
        });
    assert_eq!(u64::from(recorded_pid), pid);
    assert!(
        process_matches(recorded_pid, &start_ticks, &executable),
        "{label}: background daemon pid {recorded_pid} was no longer alive after pipe EOF"
    );

    // Confirm the background `wx serve` process still writes to its own log
    // file. Poll briefly because `wx serve` can answer `/v1/status` slightly
    // before flushing its "Daemon ready" line to `daemon.log`.
    let expected_ready_entries = if previous_generation.is_some() { 2 } else { 1 };
    wait_for_daemon_ready_log_entries(label, data, expected_ready_entries, Duration::from_secs(5));

    if let Some(stop_note) = guard.stop_now() {
        panic!("{label}: cleanup failed after passing pipe EOF check: {stop_note}");
    }
}

fn wait_for_daemon_ready_log_entries(
    label: &str,
    data: &Path,
    expected_entries: usize,
    timeout: Duration,
) {
    let log_path = data.join("daemon").join("daemon.log");
    let deadline = Instant::now() + timeout;
    let mut last_log = String::new();
    let mut last_count = 0usize;
    loop {
        if let Ok(text) = std::fs::read_to_string(&log_path) {
            last_count = text.matches("Daemon ready").count();
            last_log = text;
            if last_count >= expected_entries {
                return;
            }
        }
        if Instant::now() >= deadline {
            panic!(
                "{label}: expected at least {expected_entries} 'Daemon ready' entries in {} \
                 within {}s, found {last_count}; log={last_log:?}",
                log_path.display(),
                timeout.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Capturing stdout and stderr of `wx daemon start` via pipes (as `Command::output`,
/// shell pipelines, and child-process wrappers do) must reach EOF once `wx daemon start`
/// exits, without the detached background `wx serve` holding the caller's pipes open.
#[test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
fn wx_daemon_start_closes_captured_output_pipes() {
    let binary = wx_binary();
    let root = wechat_platform::private_tempdir("wx-pipe-start-").expect("private tempdir");
    let data = root.path().join("data");
    let server_config = init_daemon_data_dir(&data);
    let port = reserve_port();
    let mut guard = DaemonGuard::new(&binary, root.path(), &data, &server_config, port);

    let result = run_wx_daemon_piped(&binary, &data, &server_config, port, &["daemon", "start"]);
    assert_piped_daemon_closed_pipes_and_started(
        "wx daemon start",
        result,
        &mut guard,
        &data,
        None,
    );
}

/// Capturing stdout and stderr of `wx daemon restart` via pipes while restarting an
/// already-running daemon must reach EOF once `wx daemon restart` exits, without the
/// replacement background `wx serve` holding the caller's pipes open.
#[test]
#[ignore = "requires the freshly built wx executable through WX_BINARY"]
fn wx_daemon_restart_closes_captured_output_pipes() {
    let binary = wx_binary();
    let root = wechat_platform::private_tempdir("wx-pipe-restart-").expect("private tempdir");
    let data = root.path().join("data");
    let server_config = init_daemon_data_dir(&data);
    let port = reserve_port();
    let mut guard = DaemonGuard::new(&binary, root.path(), &data, &server_config, port);

    // Start the initial daemon with file-backed stdio so this setup step never
    // hangs even when the inherited-pipe bug is present.
    let initial = run_wx_to_files_bounded(
        &binary,
        root.path(),
        &data,
        &server_config,
        port,
        &["daemon", "start"],
        CHILD_EXIT_TIMEOUT,
    );
    assert!(
        !initial.timed_out && initial.status.is_some_and(|s| s.success()),
        "initial file-backed wx daemon start failed (timed_out={}, status={:?}): \
         stdout={:?} stderr={:?}",
        initial.timed_out,
        initial.status,
        initial.stdout,
        initial.stderr,
    );
    let initial_json: Value = serde_json::from_str(&initial.stdout).unwrap_or_else(|err| {
        panic!(
            "initial wx daemon start did not print JSON ({err}): stdout={:?} stderr={:?}",
            initial.stdout, initial.stderr
        );
    });
    let old_generation = initial_json
        .get("ownershipGeneration")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            panic!("initial wx daemon start missing ownershipGeneration: {initial_json}")
        })
        .to_owned();
    wait_for_daemon_ready_log_entries("initial wx daemon start", &data, 1, Duration::from_secs(5));

    let result = run_wx_daemon_piped(
        &binary,
        &data,
        &server_config,
        port,
        &["daemon", "restart", "--timeout", "15"],
    );
    assert_piped_daemon_closed_pipes_and_started(
        "wx daemon restart",
        result,
        &mut guard,
        &data,
        Some(old_generation.as_str()),
    );
}
