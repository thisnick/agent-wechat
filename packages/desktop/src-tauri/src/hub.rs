use crate::config::{self, Config, Connection};
use anyhow::{bail, Context, Result};
use rand::RngCore;
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
};
use zeroize::Zeroizing;

/// Maximum stderr bytes retained from the bundled hub for crash diagnostics.
const STDERR_TAIL_LIMIT: usize = 16 * 1024;

pub struct OwnedHub {
    pub child: Child,
    pub stderr_tail: tokio::task::JoinHandle<String>,
    pub connection: Connection,
    pub key: Zeroizing<String>,
    pub identity: Value,
}
pub fn http(connection: &Connection) -> Result<reqwest::Client> {
    config::endpoint(&connection.endpoint)?;
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    if let Some(pem) = &connection.certificate {
        builder = builder.add_root_certificate(
            reqwest::Certificate::from_pem(pem.as_bytes())
                .context("Invalid trusted certificate")?,
        );
    }
    Ok(builder.build()?)
}
pub async fn identity(connection: &Connection, key: &str) -> Result<Value> {
    let mut response = http(connection)?
        .get(format!(
            "{}/v1/status",
            connection.endpoint.trim_end_matches('/')
        ))
        .bearer_auth(key)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .context(
            "Cannot connect to the hub; check its address, certificate and whether it is running",
        )?;
    if !response.status().is_success() {
        bail!("The hub did not accept this access key");
    }
    if response
        .content_length()
        .is_some_and(|length| length > 128 * 1024)
    {
        bail!("Invalid hub response");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.context("Invalid hub response")? {
        if body.len() + chunk.len() > 128 * 1024 {
            bail!("Invalid hub response");
        }
        body.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&body).context("Invalid hub response")?;
    if value["version"]["backend"] != "native" || !value["serverId"].is_string() {
        bail!("This address is not a native agent-wechat hub");
    }
    if connection
        .server_id
        .as_ref()
        .is_some_and(|expected| value["serverId"].as_str() != Some(expected))
    {
        bail!("The hub identity changed; reconnect to confirm the new hub");
    }
    Ok(value)
}
pub fn local_connection(config: &Config) -> Connection {
    Connection {
        id: "local".into(),
        name: "This device".into(),
        endpoint: format!("http://127.0.0.1:{}", config.local_port),
        local: true,
        server_id: config
            .connections
            .iter()
            .find(|value| value.local)
            .and_then(|value| value.server_id.clone()),
        certificate: None,
    }
}
pub fn executable(resource: &Path, name: &str) -> Result<PathBuf> {
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let path = resource.join(format!("{name}{suffix}"));
    if !path.is_file() {
        bail!("A bundled executable is missing; reinstall AgentWechat");
    }
    Ok(path)
}
/// How long a hub that is still running may take to start listening.
const STARTUP_LIMIT: Duration = Duration::from_secs(10 * 60);

/// How long to wait for a newly spawned hub to exit after writing its access
/// key to stdin fails, so its startup diagnostic on stderr is reported instead
/// of a raw pipe error.
const KEY_WRITE_EXIT_WAIT: Duration = Duration::from_secs(2);

// A cancelled startup drops the child before Desktop can record it as owned.
// Clear only this child's shutdown PID before the child is dropped and can be
// reaped, so a cancelled attempt never zeroes a newer hub's PID.
struct StartingPid<'a>(Option<(&'a AtomicU32, u32)>);

impl StartingPid<'_> {
    fn clear_now(&mut self) {
        if let Some((slot, expected)) = self.0.take() {
            if expected != 0 {
                let _ = slot.compare_exchange(expected, 0, Ordering::AcqRel, Ordering::Acquire);
            }
        }
    }
}

impl Drop for StartingPid<'_> {
    fn drop(&mut self) {
        self.clear_now();
    }
}

/// Reads up to the trailing [`STDERR_TAIL_LIMIT`] bytes from a child's stderr
/// while draining the pipe so the child never blocks on stderr writes.
fn spawn_stderr_collector(
    stderr: Option<tokio::process::ChildStderr>,
) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        let Some(mut reader) = stderr else {
            return String::new();
        };
        let mut tail = std::collections::VecDeque::with_capacity(STDERR_TAIL_LIMIT);
        let mut chunk = [0u8; 1024];
        loop {
            match reader.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    for &byte in &chunk[..n] {
                        if tail.len() == STDERR_TAIL_LIMIT {
                            tail.pop_front();
                        }
                        tail.push_back(byte);
                    }
                }
            }
        }
        let bytes: Vec<u8> = tail.into_iter().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// Strips ANSI CSI escape sequences (`ESC [ ... final-byte`) from a log line.
fn strip_ansi_csi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            while let Some(&next) = chars.peek() {
                chars.next();
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// Strips ANSI CSI escapes and control characters and caps length for safe UI display.
fn display_text(text: &str, limit: usize) -> Option<String> {
    let cleaned: String = strip_ansi_csi(text)
        .chars()
        .map(|ch| if ch.is_whitespace() { ' ' } else { ch })
        .filter(|ch| !ch.is_control())
        .take(limit)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Extracts the last diagnostic from captured stderr. The hub runs with
/// `--json`, so its own error is one JSON line, shown as that error's message.
/// Its other JSON lines report state, such as that it is ready: earlier output
/// does not explain why it stopped afterwards. Anything else, such as a panic,
/// is shown as the last non-empty line.
pub fn sanitize_stderr_line(stderr: &str) -> Option<String> {
    for raw in stderr.lines().rev() {
        if let Ok(Value::Object(line)) = serde_json::from_str::<Value>(raw) {
            return display_text(line.get("error")?.get("message")?.as_str()?, 500);
        }
        if let Some(text) = display_text(raw, 200) {
            return Some(text);
        }
    }
    None
}

/// Returns whether a child exit status represents an intentional clean stop
/// (exit code 0, or SIGTERM/SIGINT on Unix) rather than an unexpected crash.
pub fn is_clean_exit(status: Option<std::process::ExitStatus>) -> bool {
    let Some(status) = status else {
        return false;
    };
    if status.success() {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        matches!(status.signal(), Some(libc::SIGTERM | libc::SIGINT))
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Formats a concise user-facing reason for an unexpected hub exit.
pub fn format_exit_reason(status: Option<std::process::ExitStatus>, stderr_tail: &str) -> String {
    let detail = sanitize_stderr_line(stderr_tail);
    let summary = match status {
        Some(status) => {
            if let Some(code) = status.code() {
                format!("The local hub exited unexpectedly (exit code {code})")
            } else {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    if let Some(signal) = status.signal() {
                        format!("The local hub exited unexpectedly (signal {signal})")
                    } else {
                        "The local hub exited unexpectedly".into()
                    }
                }
                #[cfg(not(unix))]
                {
                    "The local hub exited unexpectedly".into()
                }
            }
        }
        None => "The local hub exited unexpectedly".into(),
    };
    match detail {
        // Last, so nothing is added to a link at the end of the detail.
        Some(line) => format!("{summary}. Existing profiles were preserved. {line}"),
        None => format!("{summary}. Existing profiles were preserved."),
    }
}

/// Best-effort read-only check for whether an official WeChat desktop process
/// appears to be running on this device.
pub fn official_wechat_running() -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return false;
        };
        let my_pid = std::process::id();
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            if pid == my_pid {
                continue;
            }
            if let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) {
                if let Some(first) = cmdline.split(|&b| b == 0).next() {
                    let arg0 = String::from_utf8_lossy(first);
                    let basename = arg0
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    if matches!(
                        basename.as_str(),
                        "wechat"
                            | "wechat-universal"
                            | "wechat.exe"
                            | "weixin"
                            | "weixin.exe"
                            | "wechatappex"
                    ) {
                        return true;
                    }
                }
            }
            if let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
                let lower = comm.trim().to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "wechat"
                        | "wechat-universa"
                        | "wechat.exe"
                        | "weixin"
                        | "weixin.exe"
                        | "wechatappex"
                ) {
                    return true;
                }
            }
        }
        false
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("pgrep")
            .args(["-x", "WeChat"])
            .output()
            .is_ok_and(|output| output.status.success())
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        for image in ["WeChat.exe", "Weixin.exe"] {
            let found = std::process::Command::new("tasklist")
                .args(["/FI", &format!("IMAGENAME eq {image}"), "/NH"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .is_ok_and(|output| {
                    output.status.success()
                        && String::from_utf8_lossy(&output.stdout)
                            .to_ascii_lowercase()
                            .contains(&image.to_ascii_lowercase())
                });
            if found {
                return true;
            }
        }
        false
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

/// Read-only unauthenticated `/health` pre-check for whether a local service
/// returning a healthy JSON payload (such as another agent-wechat hub from
/// `wx daemon install` or a leftover session) is listening on the local port.
/// Never sends credentials and never stops the listener.
pub async fn other_native_hub_on_port(config: &Config) -> bool {
    let connection = local_connection(config);
    let Ok(client) = http(&connection) else {
        return false;
    };
    let Ok(mut response) = client
        .get(format!(
            "{}/health",
            connection.endpoint.trim_end_matches('/')
        ))
        .timeout(Duration::from_millis(500))
        .send()
        .await
    else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    const MAX_HEALTH_BODY: usize = 16 * 1024;
    if response
        .content_length()
        .is_some_and(|len| len > MAX_HEALTH_BODY as u64)
    {
        return false;
    }
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len().saturating_add(chunk.len()) > MAX_HEALTH_BODY {
                    return false;
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return false,
        }
    }
    serde_json::from_slice::<Value>(&bytes)
        .is_ok_and(|value| value["status"] == "ok" || value["ok"] == true)
}

async fn startup_exit_error(
    status: std::process::ExitStatus,
    mut stderr_tail: tokio::task::JoinHandle<String>,
) -> anyhow::Error {
    let tail = match tokio::time::timeout(Duration::from_millis(500), &mut stderr_tail).await {
        Ok(Ok(tail)) => tail,
        Ok(Err(_)) => String::new(),
        Err(_) => {
            stderr_tail.abort();
            String::new()
        }
    };
    if let Some(line) = sanitize_stderr_line(&tail) {
        anyhow::anyhow!(
            "The local hub stopped during startup ({status}); existing profiles were preserved. {line}"
        )
    } else {
        anyhow::anyhow!("The local hub stopped during startup; existing profiles were preserved")
    }
}

/// Writes the access key to the child's stdin pipe and closes it.
///
/// If writing or closing fails (for example, `BrokenPipe` on Unix or a
/// pipe-closed error on Windows), waits up to `exit_wait` for the child to exit
/// and reports its diagnostic through the startup-failure path. If the child is
/// still alive after `exit_wait`, clears `starting_pid`, stops the child, and
/// returns the write error without logging or including the key.
async fn write_hub_key(
    mut input: impl tokio::io::AsyncWrite + Unpin,
    key: &str,
    child: &mut Child,
    starting_pid: &mut StartingPid<'_>,
    stderr_tail: tokio::task::JoinHandle<String>,
    exit_wait: Duration,
) -> Result<tokio::task::JoinHandle<String>> {
    let write_result = async {
        input.write_all(key.as_bytes()).await?;
        input.shutdown().await
    }
    .await;
    drop(input);
    let Err(write_error) = write_result else {
        return Ok(stderr_tail);
    };
    match tokio::time::timeout(exit_wait, child.wait()).await {
        Ok(Ok(status)) => {
            starting_pid.clear_now();
            Err(startup_exit_error(status, stderr_tail).await)
        }
        Ok(Err(_)) | Err(_) => {
            starting_pid.clear_now();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.kill()).await;
            stderr_tail.abort();
            Err(write_error.into())
        }
    }
}

/// Starts this device's hub as a child of the app. `pid` holds the child's
/// process ID from the moment it is spawned, so the app can stop it while it
/// is still starting; the caller clears it once the child has stopped.
pub async fn start(
    config: &Config,
    data: &Path,
    binaries: &Path,
    key: Zeroizing<String>,
    pid: &AtomicU32,
) -> Result<OwnedHub> {
    start_with_before_key_write(config, data, binaries, key, pid, || async {}).await
}

async fn start_with_before_key_write<F, Fut>(
    config: &Config,
    data: &Path,
    binaries: &Path,
    key: Zeroizing<String>,
    pid: &AtomicU32,
    before_key_write: F,
) -> Result<OwnedHub>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    config::token(&key)?;
    wechat_platform::private_dir(data)?;
    let data = std::fs::canonicalize(data)?;
    let server_config = data.join("desktop-server.toml");
    if !server_config.exists() {
        config::private_write(&server_config, b"schemaVersion = 1\n")?;
    }
    // An occupied listener is never adopted, and an existing process is never
    // stopped here. `stop_leftover` stops one only when the user asks.
    drop(
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, config.local_port))
            .context("The local port is already in use; choose another port in desktop settings")?,
    );
    let connection = local_connection(config);
    let mut command = Command::new(executable(binaries, "wx")?);
    command
        .arg("serve")
        // The hub stops itself if the app ends without stopping it first,
        // for example after a crash or a forced quit.
        .arg("--exit-with-parent")
        // One JSON line per error, without the hints meant for a terminal.
        .arg("--json")
        .arg("--data-dir")
        .arg(&data)
        .arg("--server-config")
        .arg(&server_config)
        .arg("--listen")
        .arg(format!("127.0.0.1:{}", config.local_port))
        .arg("--token-stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Use only this package's media helpers before inherited system tools.
    let mut paths = vec![binaries.to_owned()];
    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&path));
    }
    command.env("PATH", std::env::join_paths(paths)?);
    for variable in [
        "AGENT_WECHAT_TOKEN",
        "AGENT_WECHAT_TOKEN_FILE",
        "AGENT_WECHAT_SERVER_CONFIG",
        "AGENT_WECHAT_CONFIG",
        "AGENT_WECHAT_DATA_DIR",
        "AGENT_WECHAT_COMPUTER_NAME",
    ] {
        command.env_remove(variable);
    }
    if config.network_enabled {
        let (cert, private) = tls_files(&data)?;
        command
            .arg("--network-listen")
            .arg(format!("0.0.0.0:{}", config.network_port))
            .arg("--tls-cert-file")
            .arg(cert)
            .arg("--tls-key-file")
            .arg(private);
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW, independent of signature status.
    let mut child = command.spawn().context("Cannot start the bundled hub")?;
    let child_pid = child.id().unwrap_or(0);
    pid.store(child_pid, Ordering::Release);
    let mut starting_pid = StartingPid(Some((pid, child_pid)));
    let stderr_tail = spawn_stderr_collector(child.stderr.take());
    let input = child
        .stdin
        .take()
        .context("Cannot open the hub credential pipe")?;
    before_key_write().await;
    let stderr_tail = write_hub_key(
        input,
        &key,
        &mut child,
        &mut starting_pid,
        stderr_tail,
        KEY_WRITE_EXIT_WAIT,
    )
    .await?;
    // Before it listens, the hub checks its databases, and a first start after
    // an update can copy a large one. Stopping it part-way only makes the next
    // start repeat that work, so keep waiting while the process is alive.
    let deadline = tokio::time::Instant::now() + STARTUP_LIMIT;
    loop {
        if let Some(status) = child.try_wait()? {
            starting_pid.clear_now();
            return Err(startup_exit_error(status, stderr_tail).await);
        }
        if let Ok(value) = identity(&connection, &key).await {
            if value["pid"].as_u64() != child.id().map(u64::from)
                || value["dataDir"].as_str() != data.to_str()
            {
                bail!("The listener belongs to a different hub; it was not adopted");
            }
            starting_pid.0 = None;
            return Ok(OwnedHub {
                child,
                stderr_tail,
                connection,
                key,
                identity: value,
            });
        }
        if tokio::time::Instant::now() >= deadline {
            bail!("The local hub did not become ready in time");
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}
pub async fn send_shutdown(connection: &Connection, key: &str, identity: &Value) -> Result<()> {
    let response = http(connection)?
        .post(format!("{}/v1/daemon/shutdown", connection.endpoint))
        .bearer_auth(key)
        .json(&json!({
            "pid": identity["pid"],
            "serverId": identity["serverId"],
            "ownershipGeneration": identity["ownershipGeneration"]
        }))
        .timeout(Duration::from_secs(5))
        .send()
        .await?;
    if !response.status().is_success() {
        bail!("The local hub refused the shutdown request");
    }
    Ok(())
}
pub async fn stop(hub: &mut OwnedHub) -> Result<()> {
    if hub.child.try_wait()?.is_some() {
        return Ok(());
    }
    send_shutdown(&hub.connection, hub.key.as_str(), &hub.identity).await?;
    tokio::time::timeout(Duration::from_secs(35), hub.child.wait())
        .await
        .context("The hub is still stopping; wait before trying again")??;
    Ok(())
}
/// The identity of a hub that an earlier run of this app left running: it
/// listens on the local port, uses this app's data folder and accepts this
/// app's saved key. Anything else on the port is never stopped.
pub async fn leftover(config: &Config, data: &Path, key: &str) -> Option<Value> {
    let data = std::fs::canonicalize(data).ok()?;
    let value = identity(&local_connection(config), key).await.ok()?;
    (value["dataDir"].as_str() == data.to_str()).then_some(value)
}
/// Asks a hub found by [`leftover`] to stop, and waits until it has exited.
pub async fn stop_leftover(config: &Config, data: &Path, key: &str) -> Result<()> {
    let value = leftover(config, data, key)
        .await
        .context("No hub from an earlier run is using the local port")?;
    let pid = value["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .context("Invalid hub response")?;
    let connection = local_connection(config);
    let response = http(&connection)?.post(format!("{}/v1/daemon/shutdown", connection.endpoint))
        .bearer_auth(key).json(&json!({"pid":value["pid"],"serverId":value["serverId"],"ownershipGeneration":value["ownershipGeneration"]}))
        .timeout(Duration::from_secs(5)).send().await?;
    if !response.status().is_success() {
        bail!("The earlier hub refused the shutdown request");
    }
    // It is not this app's child, so wait for the process itself to go away.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    while wechat_platform::process_identity(pid).is_some() {
        if tokio::time::Instant::now() >= deadline {
            bail!("The earlier hub is still stopping; wait before trying again");
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    Ok(())
}
pub fn fresh_key() -> Zeroizing<String> {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    Zeroizing::new(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
pub fn tls_files(data: &Path) -> Result<(PathBuf, PathBuf)> {
    let cert = data.join("network/certificate.pem");
    let key = data.join("network/private-key.pem");
    if cert.exists() && key.exists() {
        return Ok((cert, key));
    }
    if cert.exists() || key.exists() {
        bail!("The network certificate is incomplete; existing files were preserved");
    }
    let mut names = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    names.extend(
        wechat_platform::local_ipv4_addresses()?
            .iter()
            .map(ToString::to_string),
    );
    let rcgen::CertifiedKey {
        cert: certificate,
        signing_key,
    } = rcgen::generate_simple_self_signed(names)?;
    config::private_write(&key, signing_key.serialize_pem().as_bytes())?;
    config::private_write(&cert, certificate.pem().as_bytes())?;
    Ok((cert, key))
}

#[cfg(test)]
pub(crate) fn test_port() -> u16 {
    tests::reserve_port()
}

#[cfg(test)]
mod tests {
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
}
