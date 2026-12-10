use anyhow::{ensure, Context, Result};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};
use wechat_core::Core;
use wechat_simulator::{adapter::SimulatorUpstream, counts, engine::Engine, service, workspace};

#[derive(Parser)]
#[command(
    name = "wx-dev",
    about = "Local synthetic upstream and real hub development environment"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}
#[derive(Subcommand)]
enum Commands {
    /// Start the simulator and real hub. No production WeChat connection is made.
    Dev {
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        keep_state: bool,
        #[arg(long)]
        reset: bool,
        #[arg(long, default_value = "basic")]
        scenario: String,
    },
    /// Run only the local scenario service, for regression/process tests.
    Upstream {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long, default_value = "127.0.0.1:0")]
        listen: SocketAddr,
    },
    /// Run the actual hub with the explicit local simulator adapter. Besides
    /// the daemon's API it serves its in-memory work counts as JSON at
    /// `/wx-dev/counts`, to the same token.
    Hub {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long)]
        upstream: SocketAddr,
        #[arg(long, default_value = "127.0.0.1:0")]
        listen: SocketAddr,
        /// Print the work counts as one JSON line on stdout after the hub has
        /// stopped and closed its store, so shutdown's own work is counted
        #[arg(long)]
        print_counts_on_exit: bool,
    },
    /// Report, as JSON, what a stopped hub keeps in each account's runtime
    /// table and any database copies left beside its stores. It never writes a
    /// database, but reading one that has a log to replay creates its WAL index.
    Audit {
        /// Data folder given to `hub`
        #[arg(long)]
        data_dir: PathBuf,
    },
    /// Probe a live WAL-mode SQLite database from a second process: verify its
    /// POSIX WAL locks (UNIX_SHM_DMS + main SHARED_LOCK) are held by `pid`,
    /// join with a normal non-immutable SQLite connection, read, and close
    /// without truncating `-shm` (#1209).
    WalProbe {
        /// Path to the live SQLite database file (`control.sqlite` or `registry.sqlite`)
        #[arg(long)]
        database: PathBuf,
        /// Expected PID of the running hub holding SQLite's WAL locks
        #[arg(long)]
        pid: Option<u32>,
    },
}
#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Commands::Dev {
            data_dir,
            keep_state,
            reset,
            scenario,
        } => dev(data_dir, keep_state, reset, &scenario).await,
        Commands::Upstream { data_dir, listen } => upstream(&data_dir, listen).await,
        Commands::Hub {
            data_dir,
            upstream,
            listen,
            print_counts_on_exit,
        } => hub(&data_dir, upstream, listen, print_counts_on_exit).await,
        Commands::Audit { data_dir } => audit(&data_dir),
        Commands::WalProbe { database, pid } => wal_probe(&database, pid),
    }
}
fn wal_probe(database: &Path, pid: Option<u32>) -> Result<()> {
    let report = wechat_store::probe_wal_locks(database, pid)?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}
/// Reads each account's `control.sqlite`. Run it only while the hub is stopped.
fn audit(root: &Path) -> Result<()> {
    fn leftovers(
        directory: &Path,
        admission: &mut Vec<String>,
        recovery: &mut Vec<String>,
    ) -> Result<()> {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path().display().to_string();
            if name.starts_with(".sqlite-admission-") {
                admission.push(path);
            } else if name.starts_with(".sqlite-recovery-") {
                recovery.push(path);
            }
        }
        Ok(())
    }
    let hub = root.join("hub");
    let (mut admission, mut recovery) = (vec![], vec![]);
    let mut accounts = serde_json::Map::new();
    if hub.is_dir() {
        leftovers(&hub, &mut admission, &mut recovery)?;
        let directory = hub.join("accounts");
        if directory.is_dir() {
            for entry in std::fs::read_dir(&directory)? {
                let entry = entry?;
                let agent = entry.path().join("agent");
                let database = agent.join("control.sqlite");
                if !database.is_file() {
                    continue;
                }
                leftovers(&agent, &mut admission, &mut recovery)?;
                let size = |suffix: &str| {
                    std::fs::metadata(agent.join(format!("control.sqlite{suffix}")))
                        .map_or(0, |m| m.len())
                };
                let (wal, journal) = (size("-wal"), size("-journal"));
                // With nothing to replay, `immutable` opens without locks or a
                // WAL index. Otherwise read normally so committed log frames count.
                let mode = if wal == 0 && journal == 0 {
                    "immutable=1"
                } else {
                    "mode=ro"
                };
                let uri = format!("file:{}?{mode}", uri_path(&database));
                let db = rusqlite::Connection::open_with_flags(
                    uri,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                        | rusqlite::OpenFlags::SQLITE_OPEN_URI
                        | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )?;
                let mut report = serde_json::to_value(wechat_store::audit_runtime(&db)?)?;
                report["fileBytes"] = json!(std::fs::metadata(&database)?.len());
                report["walBytes"] = json!(wal);
                report["journalBytes"] = json!(journal);
                // Staged sync replies, of messages and of Moments, not yet applied.
                report["pendingSync"] = json!(db.query_row(
                    "SELECT count(*) FROM apply_intents WHERE state!='projected'",
                    [],
                    |r| r.get::<_, i64>(0)
                )?);
                accounts.insert(entry.file_name().to_string_lossy().into_owned(), report);
            }
        }
    }
    admission.sort();
    recovery.sort();
    println!(
        "{}",
        json!({"accounts":accounts,"leftovers":{"admission":admission,"recovery":recovery}})
    );
    Ok(())
}
/// Percent-encodes the characters a SQLite URI path treats specially.
fn uri_path(path: &Path) -> String {
    let mut out = String::new();
    for c in path.display().to_string().chars() {
        match c {
            '%' | '?' | '#' | ' ' => out.push_str(&format!("%{:02X}", c as u32)),
            _ => out.push(c),
        }
    }
    out
}
fn loopback(address: SocketAddr) -> Result<()> {
    ensure!(address.ip().is_loopback(), "simulator_requires_loopback");
    Ok(())
}
async fn upstream(root: &Path, listen: SocketAddr) -> Result<()> {
    loopback(listen)?;
    let root = workspace::prepare(root)?;
    let _lease = workspace::lease(&root, "upstream")?;
    let engine = Arc::new(Engine::open(&root.join("upstream.sqlite"))?);
    let token = workspace::token(&root, "simulator-token")?;
    let (router, stopping) = service::router(engine, &token)?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    println!(
        "{}",
        json!({"state":"ready","upstream":listener.local_addr()?,"controlTokenFile":root.join("simulator-token")})
    );
    axum::serve(listener,router).with_graceful_shutdown(async move {
        tokio::select! {
            _=tokio::signal::ctrl_c()=>{},
            _=async {while !stopping.load(Ordering::Acquire) {tokio::time::sleep(Duration::from_millis(50)).await;}}=>{},
        }
    }).await?;
    Ok(())
}
async fn hub(
    root: &Path,
    upstream: SocketAddr,
    listen: SocketAddr,
    print_counts: bool,
) -> Result<()> {
    loopback(listen)?;
    loopback(upstream)?;
    let root = workspace::prepare(root)?;
    let _lease = workspace::lease(&root, "hub")?;
    let hub = workspace::hub_directory(&root)?;
    let token = workspace::token(&root, "hub-token")?;
    let upstream = Arc::new(SimulatorUpstream::new(
        upstream,
        workspace::token(&root, "simulator-token")?,
    )?);
    let store = Arc::new(wechat_store::Store::open(&hub)?);
    let core = Core::with_upstream(store, None, upstream)?;
    core.configure_profile_format_key(&[9; 16])?;
    core.start_workers()?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    println!(
        "{}",
        json!({"state":"ready","endpoint":format!("http://{}",listener.local_addr()?),"tokenFile":root.join("hub-token"),"serverId":core.store.server_id,"pid":std::process::id(),"ownershipGeneration":core.ownership_generation})
    );
    let stopping = core.clone();
    let serve_result = axum::serve(listener, counts::hub_router(core.clone(), &token))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _=tokio::signal::ctrl_c()=>{stopping.shutdown();},
                _=async {while !stopping.stopping.load(Ordering::Acquire) {tokio::time::sleep(Duration::from_millis(50)).await;}}=>{},
            }
        })
        .await;
    core.shutdown();
    let close_result = core.store.close();
    if print_counts {
        let report = counts::CountsReport::of(&core);
        println!("{}", json!({"state":"stopped","counts":report}));
    }
    serve_result?;
    close_result?;
    Ok(())
}
struct Process {
    child: Child,
    ready: Value,
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}
async fn start(args: &[&std::ffi::OsStr]) -> Result<Process> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .context("simulator_child_stdout_unavailable")?;
    let mut lines = BufReader::new(stdout).lines();
    let ready: Result<Value> = async {
        let line = tokio::time::timeout(Duration::from_secs(30), lines.next_line())
            .await??
            .context("simulator_child_stopped_before_ready")?;
        let ready: Value = serde_json::from_str(&line)?;
        ensure!(ready["state"] == "ready", "simulator_child_not_ready");
        let endpoint = ready["endpoint"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| {
                ready["upstream"]
                    .as_str()
                    .map(|address| format!("http://{address}"))
            })
            .context("simulator_child_endpoint_unavailable")?;
        let response = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()?
            .get(format!("{endpoint}/health"))
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        ensure!(response["status"] == "ok", "simulator_child_health_failed");
        Ok(ready)
    }
    .await;
    match ready {
        Ok(ready) => Ok(Process { child, ready }),
        Err(error) => {
            let _ = child.kill().await;
            Err(error)
        }
    }
}
async fn stop(process: &mut Process, url: &str, token: &str, path: &str) -> Result<()> {
    if process.child.try_wait()?.is_some() {
        return Ok(());
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()?;
    let _ = client
        .post(format!("{url}{path}"))
        .bearer_auth(token)
        .json(&process.ready)
        .send()
        .await;
    if tokio::time::timeout(Duration::from_secs(5), process.child.wait())
        .await
        .is_err()
    {
        process.child.kill().await?;
    }
    Ok(())
}
async fn dev(data_dir: Option<PathBuf>, keep: bool, reset: bool, scenario: &str) -> Result<()> {
    ensure!(scenario == "basic", "unknown_simulator_scenario");
    let scratch = if data_dir.is_none() {
        Some(wechat_platform::private_tempdir("agent-wechat-dev-")?)
    } else {
        None
    };
    let root = workspace::prepare(
        data_dir
            .as_deref()
            .or_else(|| scratch.as_ref().map(|t| t.path()))
            .context("simulator_data_directory_required")?,
    )?;
    let _lease = workspace::lease(&root, "launcher")?;
    if reset {
        workspace::reset(&root)?;
    }
    let control_token = workspace::token(&root, "simulator-token")?;
    let hub_token = workspace::token(&root, "hub-token")?;
    let mut remote = start(&["upstream".as_ref(), "--data-dir".as_ref(), root.as_os_str()]).await?;
    let address = remote.ready["upstream"]
        .as_str()
        .context("simulator_address_unavailable")?
        .to_owned();
    let local = start(&[
        "hub".as_ref(),
        "--data-dir".as_ref(),
        root.as_os_str(),
        "--upstream".as_ref(),
        address.as_ref(),
    ])
    .await;
    let mut local = match local {
        Ok(local) => local,
        Err(error) => {
            let _ = stop(
                &mut remote,
                &format!("http://{address}"),
                &control_token,
                "/shutdown",
            )
            .await;
            return Err(error);
        }
    };
    let endpoint = local.ready["endpoint"]
        .as_str()
        .context("hub_endpoint_unavailable")?
        .to_owned();
    println!(
        "{}",
        json!({"state":"ready","scenario":scenario,"dataDir":root,"endpoint":endpoint,"tokenFile":root.join("hub-token"),"upstream":address,"controlTokenFile":root.join("simulator-token")})
    );
    eprintln!("Local simulator and Rust hub ready. Use the existing SDK/API with the token files above. Press Ctrl+C to stop.");
    if keep {
        if let Some(scratch) = scratch {
            scratch.keep();
        }
    } else if let Some(scratch) = scratch {
        return run_until_stop(
            &mut local,
            &mut remote,
            &endpoint,
            &address,
            &hub_token,
            &control_token,
            Some(scratch),
        )
        .await;
    }
    run_until_stop(
        &mut local,
        &mut remote,
        &endpoint,
        &address,
        &hub_token,
        &control_token,
        None,
    )
    .await
}
async fn run_until_stop(
    local: &mut Process,
    remote: &mut Process,
    endpoint: &str,
    address: &str,
    hub_token: &str,
    control_token: &str,
    _scratch: Option<wechat_platform::PrivateTempDir>,
) -> Result<()> {
    let outcome = tokio::select! {
        result=tokio::signal::ctrl_c()=>result.map_err(Into::into),
        status=local.child.wait()=>Err(anyhow::anyhow!("hub_child_stopped: {:?}",status)),
        status=remote.child.wait()=>Err(anyhow::anyhow!("simulator_child_stopped: {:?}",status)),
    };
    let local_stopped = stop(local, endpoint, hub_token, "/v1/daemon/shutdown").await;
    let remote_stopped = stop(
        remote,
        &format!("http://{address}"),
        control_token,
        "/shutdown",
    )
    .await;
    outcome.and(local_stopped).and(remote_stopped)
}
