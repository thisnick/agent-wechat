//! External handler runner and one-way SSE consumer for `wx unsafe pushes listen`
//! and `wx unsafe pushes replay`.

use super::{ack_push, fetch_push_detail, MAX_SSE_FRAME_BYTES};
use crate::{outcome, output::Output, remote::Remote, set_exit};
use anyhow::{bail, Result};
use base64::Engine as _;
use fs2::FileExt;
use futures_util::StreamExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use wechat_core::{
    UnsafePushAckOutcome, UnsafePushItem, UnsafePushStreamCaughtUp, UnsafePushStreamEvent,
    UnsafePushStreamHello,
};
use zeroize::Zeroizing;

/// Upper bound on exhausted push IDs retained in memory by a long-running listener.
const MAX_EXHAUSTED_TRACKED: usize = 4096;

pub(crate) struct ListenOptions {
    pub(crate) timeout: Duration,
    pub(crate) max_retries: u32,
    pub(crate) inherit_token_env: bool,
    pub(crate) allow_concurrent: bool,
    pub(crate) once: bool,
    pub(crate) lock_dir: Option<PathBuf>,
    pub(crate) retry_base: Duration,
}

pub(crate) enum HandlerOutcome {
    Success,
    Interrupted,
    Failed(String),
}

struct QueuedPush {
    event: UnsafePushStreamEvent,
    attempts: u32,
    next_try: Instant,
}

#[derive(Default)]
struct PushFrames {
    buffer: Vec<u8>,
    data: Vec<String>,
    size: usize,
    event_type: String,
}

enum SseFrame {
    Hello(UnsafePushStreamHello),
    Push(Box<UnsafePushStreamEvent>),
    CaughtUp,
    Error(String),
}

impl PushFrames {
    fn feed(&mut self, bytes: &[u8]) -> Result<Vec<SseFrame>> {
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() > MAX_SSE_FRAME_BYTES {
            bail!("unsafe push SSE frame exceeds bound");
        }
        let mut out = Vec::new();
        while let Some(idx) = self.buffer.iter().position(|b| *b == b'\n') {
            let line_bytes: Vec<u8> = self.buffer.drain(..=idx).collect();
            let line = std::str::from_utf8(&line_bytes[..line_bytes.len() - 1])
                .map_err(|_| anyhow::anyhow!("invalid UTF-8 in unsafe push SSE stream"))?
                .trim_end_matches('\r');
            if line.is_empty() {
                if !self.data.is_empty() {
                    let payload = self.data.join("\n");
                    match self.event_type.as_str() {
                        "hello" => {
                            let hello: UnsafePushStreamHello = serde_json::from_str(&payload)
                                .map_err(|_| {
                                    anyhow::anyhow!("invalid hello frame on unsafe push stream")
                                })?;
                            out.push(SseFrame::Hello(hello));
                        }
                        "push" | "" => {
                            let push: UnsafePushStreamEvent = serde_json::from_str(&payload)
                                .map_err(|_| {
                                    anyhow::anyhow!("invalid push frame on unsafe push stream")
                                })?;
                            out.push(SseFrame::Push(Box::new(push)));
                        }
                        "caught_up" => {
                            let _: UnsafePushStreamCaughtUp = serde_json::from_str(&payload)
                                .map_err(|_| {
                                    anyhow::anyhow!("invalid caught_up frame on unsafe push stream")
                                })?;
                            out.push(SseFrame::CaughtUp);
                        }
                        "error" => {
                            let code = serde_json::from_str::<Value>(&payload)
                                .ok()
                                .and_then(|v| v["error"]["code"].as_str().map(str::to_owned))
                                .unwrap_or_else(|| "stream_failed".to_owned());
                            out.push(SseFrame::Error(code));
                        }
                        _ => {}
                    }
                }
                self.data.clear();
                self.size = 0;
                self.event_type.clear();
            } else if let Some(data) = line.strip_prefix("data:") {
                let data = data.strip_prefix(' ').unwrap_or(data);
                self.size += data.len();
                if self.size > MAX_SSE_FRAME_BYTES {
                    bail!("unsafe push SSE payload exceeds bound");
                }
                self.data.push(data.to_owned());
            } else if let Some(kind) = line.strip_prefix("event:") {
                self.event_type = kind.trim_start_matches(' ').to_owned();
            }
        }
        Ok(out)
    }
}

pub(crate) fn acquire_listener_lock(
    daemon_key: &str,
    account: &str,
    override_dir: Option<&Path>,
) -> Result<File> {
    let dir = match override_dir {
        Some(path) => path.to_owned(),
        None => crate::config::default_data_dir(&crate::config::Environment::capture())
            .map(|(p, _)| p.join("unsafe-push-locks"))
            .unwrap_or_else(|| std::env::temp_dir().join("agent-wechat-unsafe-push-locks")),
    };
    wechat_platform::private_dir(&dir).map_err(|_| {
        outcome::failure(
            2,
            "invalid_configuration_or_input",
            "cannot create private directory for unsafe push listener lock",
        )
    })?;
    let mut hasher = Sha256::new();
    hasher.update(daemon_key.as_bytes());
    hasher.update([0]);
    hasher.update(account.as_bytes());
    let lock_path = dir.join(format!("listener-{:x}.lock", hasher.finalize()));
    let file = wechat_platform::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .custom_flags(wechat_platform::NOFOLLOW)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|_| {
            outcome::failure(
                2,
                "invalid_configuration_or_input",
                "cannot open unsafe push listener lock file",
            )
        })?;
    file.try_lock_exclusive().map_err(|_| {
        outcome::failure(
            2,
            "listener_already_running",
            "another local `wx unsafe pushes listen` process is already running for this daemon and account (pass --allow-concurrent to override)",
        )
    })?;
    Ok(file)
}

#[derive(Default)]
struct ListenState {
    ready_queue: VecDeque<QueuedPush>,
    retry_map: BTreeMap<String, QueuedPush>,
    exhausted: HashSet<String>,
    exhausted_order: VecDeque<String>,
}

impl ListenState {
    fn mark_exhausted(&mut self, push_id: String) {
        if self.exhausted.insert(push_id.clone()) {
            self.exhausted_order.push_back(push_id);
            while self.exhausted_order.len() > MAX_EXHAUSTED_TRACKED {
                if let Some(oldest) = self.exhausted_order.pop_front() {
                    self.exhausted.remove(&oldest);
                }
            }
        }
    }
}

enum SessionEnd {
    Done,
    Interrupted,
    Disconnected,
}

enum StepOutcome {
    Continue,
    Interrupted,
}

pub(crate) async fn run_listen(
    r: &Remote,
    command: &[String],
    opts: ListenOptions,
    output: Output,
) -> Result<()> {
    let account = r.account()?.to_owned();
    // Key the local advisory lock from the normalized daemon URL + account so
    // a least-privilege `unsafe-read` token never needs `GET /v1/status` (`read` scope).
    let daemon_key = r.base.as_str().trim_end_matches('/');
    let _lock = if opts.allow_concurrent {
        None
    } else {
        Some(acquire_listener_lock(
            daemon_key,
            &account,
            opts.lock_dir.as_deref(),
        )?)
    };

    let mut interrupted = crate::ctrl_c::CtrlC::register()?;
    if interrupted.check()? {
        set_exit(130);
        return Ok(());
    }

    let mut backoff_ms = 250u64;
    let mut state = ListenState::default();

    loop {
        let route = r.path("unsafe/pushes/stream")?;
        let response = tokio::select! {
            biased;
            res = &mut interrupted => {
                res?;
                set_exit(130);
                return Ok(());
            }
            resp = r.response(reqwest::Method::GET, &route, None, None) => resp,
        };
        let response = match response {
            Ok(resp) => {
                backoff_ms = 250;
                resp
            }
            Err(error) => {
                let (exit, _) = outcome::classify(&error);
                if exit == 4 || exit == 2 || opts.once {
                    return Err(error);
                }
                eprintln!("Unsafe push stream unavailable; retrying in {backoff_ms}ms");
                if wait_backoff(&mut interrupted, backoff_ms).await? {
                    return Ok(());
                }
                backoff_ms = (backoff_ms * 2).min(30_000);
                continue;
            }
        };
        match serve_sse_session(
            r,
            &account,
            command,
            response,
            &opts,
            output,
            &mut interrupted,
            &mut state,
        )
        .await?
        {
            SessionEnd::Done => return Ok(()),
            SessionEnd::Interrupted => {
                set_exit(130);
                return Ok(());
            }
            SessionEnd::Disconnected => {
                if opts.once && state.retry_map.is_empty() && state.ready_queue.is_empty() {
                    return Ok(());
                }
                if wait_backoff(&mut interrupted, backoff_ms).await? {
                    return Ok(());
                }
                backoff_ms = (backoff_ms * 2).min(30_000);
            }
        }
    }
}

async fn wait_backoff(interrupted: &mut crate::ctrl_c::CtrlC, backoff_ms: u64) -> Result<bool> {
    tokio::select! {
        biased;
        res = interrupted => {
            res?;
            set_exit(130);
            Ok(true)
        }
        _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => Ok(false),
    }
}

#[allow(clippy::too_many_arguments)]
async fn serve_sse_session(
    r: &Remote,
    account: &str,
    command: &[String],
    response: reqwest::Response,
    opts: &ListenOptions,
    output: Output,
    interrupted: &mut crate::ctrl_c::CtrlC,
    state: &mut ListenState,
) -> Result<SessionEnd> {
    if !response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"))
    {
        bail!("unsafe push stream endpoint did not return text/event-stream");
    }
    let mut stream = response.bytes_stream();
    let mut parser = PushFrames::default();
    let mut seen_in_session: HashSet<String> = HashSet::new();
    let mut saw_hello = false;
    let mut caught_up = false;

    loop {
        drain_due_retries(&mut state.retry_map, &mut state.ready_queue);
        while let Some(job) = state.ready_queue.pop_front() {
            if matches!(
                process_one_push(r, account, command, job, opts, output, interrupted, state)
                    .await?,
                StepOutcome::Interrupted
            ) {
                return Ok(SessionEnd::Interrupted);
            }
        }
        if opts.once && caught_up && state.ready_queue.is_empty() && state.retry_map.is_empty() {
            return Ok(SessionEnd::Done);
        }
        let next_retry = next_retry_deadline(&state.retry_map);
        let next_chunk = tokio::select! {
            biased;
            res = &mut *interrupted => {
                res?;
                return Ok(SessionEnd::Interrupted);
            }
            _ = sleep_until_opt(next_retry), if next_retry.is_some() => continue,
            chunk = stream.next() => chunk,
        };
        let Some(next_chunk) = next_chunk else {
            if opts.once && saw_hello {
                return drain_remaining_once(r, account, command, opts, output, interrupted, state)
                    .await;
            }
            return Ok(SessionEnd::Disconnected);
        };
        let Ok(chunk) = next_chunk else {
            return Ok(SessionEnd::Disconnected);
        };
        for frame in parser.feed(&chunk)? {
            match frame {
                SseFrame::Hello(hello) => {
                    saw_hello = true;
                    if hello.listeners > 1 {
                        eprintln!(
                            "Warning: {} unsafe push listeners are connected to account {}; \
                             unacknowledged pushes are delivered to every listener.",
                            hello.listeners, account
                        );
                    }
                    if hello.evicted_count > 0 {
                        eprintln!(
                            "Warning: {} unacknowledged unsafe push(es) were evicted by retention limits.",
                            hello.evicted_count
                        );
                    }
                }
                SseFrame::CaughtUp => {
                    caught_up = true;
                }
                SseFrame::Push(push) => {
                    let id = push.item.id.clone();
                    if state.exhausted.contains(&id)
                        || state.retry_map.contains_key(&id)
                        || !seen_in_session.insert(id)
                    {
                        continue;
                    }
                    state.ready_queue.push_back(QueuedPush {
                        event: *push,
                        attempts: 0,
                        next_try: Instant::now(),
                    });
                }
                SseFrame::Error(code) => {
                    eprintln!("Unsafe push stream closed with error: {code}");
                    return Ok(SessionEnd::Disconnected);
                }
            }
        }
    }
}

async fn drain_remaining_once(
    r: &Remote,
    account: &str,
    command: &[String],
    opts: &ListenOptions,
    output: Output,
    interrupted: &mut crate::ctrl_c::CtrlC,
    state: &mut ListenState,
) -> Result<SessionEnd> {
    loop {
        drain_due_retries(&mut state.retry_map, &mut state.ready_queue);
        while let Some(job) = state.ready_queue.pop_front() {
            if matches!(
                process_one_push(r, account, command, job, opts, output, interrupted, state)
                    .await?,
                StepOutcome::Interrupted
            ) {
                return Ok(SessionEnd::Interrupted);
            }
        }
        let Some(deadline) = next_retry_deadline(&state.retry_map) else {
            return Ok(SessionEnd::Done);
        };
        tokio::select! {
            biased;
            res = &mut *interrupted => {
                res?;
                return Ok(SessionEnd::Interrupted);
            }
            _ = sleep_until_opt(Some(deadline)) => {}
        }
    }
}

fn drain_due_retries(
    retry_map: &mut BTreeMap<String, QueuedPush>,
    ready_queue: &mut VecDeque<QueuedPush>,
) {
    let now = Instant::now();
    let due_ids: Vec<String> = retry_map
        .iter()
        .filter(|(_, job)| job.next_try <= now)
        .map(|(id, _)| id.clone())
        .collect();
    for id in due_ids {
        if let Some(job) = retry_map.remove(&id) {
            ready_queue.push_back(job);
        }
    }
}

fn next_retry_deadline(retry_map: &BTreeMap<String, QueuedPush>) -> Option<Instant> {
    retry_map.values().map(|job| job.next_try).min()
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    if let Some(target) = deadline {
        let now = Instant::now();
        if target > now {
            tokio::time::sleep(target - now).await;
        }
    }
}

fn schedule_retry_or_exhaust(
    mut job: QueuedPush,
    reason: String,
    opts: &ListenOptions,
    output: Output,
    state: &mut ListenState,
) -> Result<()> {
    let push_id = job.event.item.id.clone();
    if job.attempts < opts.max_retries {
        let shift = job.attempts.min(4);
        let delay = opts
            .retry_base
            .saturating_mul(1u32 << shift)
            .min(Duration::from_secs(32));
        job.attempts += 1;
        job.next_try = Instant::now() + delay;
        eprintln!(
            "Handler failed for push {push_id} ({reason}); retrying in {}s \
             (retry {}/{}, continuing newer pushes)",
            delay.as_secs_f32(),
            job.attempts,
            opts.max_retries
        );
        state.retry_map.insert(push_id, job);
    } else {
        let total_attempts = job.attempts + 1;
        eprintln!(
            "Push {push_id} exhausted retries ({total_attempts} attempt(s); last failure: {reason}). \
             Push remains pending and listed; re-run with `wx unsafe pushes replay {push_id} -- <CMD>` \
             or dismiss with `wx unsafe pushes ack {push_id} --outcome ignored`."
        );
        if output.is_json() {
            println!(
                "{}",
                serde_json::to_string(&json!({
                    "pushId": push_id,
                    "status": "retries_exhausted",
                    "attempts": total_attempts,
                    "lastError": reason,
                }))?
            );
        }
        state.mark_exhausted(push_id);
    }
    Ok(())
}

fn is_gone_push_error(error: &anyhow::Error) -> bool {
    let (_, code) = outcome::classify(error);
    matches!(
        code.as_str(),
        "unsafe_push_expired" | "unsafe_push_not_found"
    )
}

#[allow(clippy::too_many_arguments)]
async fn process_one_push(
    r: &Remote,
    account: &str,
    command: &[String],
    job: QueuedPush,
    opts: &ListenOptions,
    output: Output,
    interrupted: &mut crate::ctrl_c::CtrlC,
    state: &mut ListenState,
) -> Result<StepOutcome> {
    let push_id = job.event.item.id.clone();
    let raw_bytes: Zeroizing<Vec<u8>> = if job.event.payload_omitted {
        match fetch_push_detail(r, &push_id).await {
            Ok(detail) => Zeroizing::new(
                base64::engine::general_purpose::STANDARD
                    .decode(&detail.payload_base64)
                    .map_err(|_| anyhow::anyhow!("daemon returned invalid base64 push payload"))?,
            ),
            Err(err) if is_gone_push_error(&err) => {
                eprintln!(
                    "Warning: skipping push {push_id} because it was evicted or removed before fetch."
                );
                return Ok(StepOutcome::Continue);
            }
            Err(err) => {
                let (exit, code) = outcome::classify(&err);
                if exit == 4 || exit == 2 {
                    return Err(err);
                }
                schedule_retry_or_exhaust(
                    job,
                    format!("fetch failed ({code})"),
                    opts,
                    output,
                    state,
                )?;
                return Ok(StepOutcome::Continue);
            }
        }
    } else if let Some(b64) = job.event.payload_base64.as_deref() {
        Zeroizing::new(
            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|_| anyhow::anyhow!("daemon returned invalid base64 push payload"))?,
        )
    } else {
        Zeroizing::new(Vec::new())
    };

    match invoke_handler_cancellable(
        command,
        account,
        &job.event.item,
        &raw_bytes,
        opts.timeout,
        opts.inherit_token_env,
        Some(interrupted),
    )
    .await
    {
        HandlerOutcome::Interrupted => Ok(StepOutcome::Interrupted),
        HandlerOutcome::Success => match ack_push(r, &push_id, UnsafePushAckOutcome::Handled).await
        {
            Ok(_) => {
                if output.is_json() {
                    println!(
                        "{}",
                        serde_json::to_string(&json!({
                            "pushId": push_id,
                            "status": "handled",
                            "attempts": job.attempts + 1,
                        }))?
                    );
                } else {
                    eprintln!("Handled push {push_id} (attempt {})", job.attempts + 1);
                }
                Ok(StepOutcome::Continue)
            }
            Err(err) if is_gone_push_error(&err) => {
                eprintln!(
                    "Warning: push {push_id} was evicted or removed before acknowledgment completed."
                );
                Ok(StepOutcome::Continue)
            }
            Err(err) => {
                let (exit, code) = outcome::classify(&err);
                if exit == 4 || exit == 2 {
                    return Err(err);
                }
                schedule_retry_or_exhaust(
                    job,
                    format!("ack failed ({code})"),
                    opts,
                    output,
                    state,
                )?;
                Ok(StepOutcome::Continue)
            }
        },
        HandlerOutcome::Failed(reason) => {
            schedule_retry_or_exhaust(job, reason, opts, output, state)?;
            Ok(StepOutcome::Continue)
        }
    }
}

pub(crate) async fn invoke_handler(
    command: &[String],
    account: &str,
    item: &UnsafePushItem,
    raw_bytes: &[u8],
    timeout: Duration,
    inherit_token_env: bool,
) -> HandlerOutcome {
    invoke_handler_cancellable(
        command,
        account,
        item,
        raw_bytes,
        timeout,
        inherit_token_env,
        None,
    )
    .await
}

pub(crate) async fn invoke_handler_cancellable(
    command: &[String],
    account: &str,
    item: &UnsafePushItem,
    raw_bytes: &[u8],
    timeout: Duration,
    inherit_token_env: bool,
    interrupted: Option<&mut crate::ctrl_c::CtrlC>,
) -> HandlerOutcome {
    let mut cmd = tokio::process::Command::new(&command[0]);
    cmd.args(&command[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    if !inherit_token_env {
        // Strip every AGENT_WECHAT_TOKEN* variable so no scoped or owner bearer
        // token leaks to the external handler unless explicitly opted in.
        for (key, _) in std::env::vars_os() {
            if key
                .to_str()
                .is_some_and(|name| name.starts_with("AGENT_WECHAT_TOKEN"))
            {
                cmd.env_remove(key);
            }
        }
    }
    // Always clear optional WX_* metadata keys before setting only those present
    // on this push so stale values from the parent shell never leak through.
    cmd.env_remove("WX_COMMAND_ID")
        .env_remove("WX_MESSAGE_TYPE")
        .env_remove("WX_APP_MESSAGE_TYPE")
        .env_remove("WX_MESSAGE_ID")
        .env("WX_PUSH_ID", &item.id)
        .env("WX_ACCOUNT_ID", account)
        .env("WX_PUSH_SOURCE", item.source.as_str())
        .env("WX_PUSH_STREAM", &item.stream);
    if let Some(c) = item.command_id {
        cmd.env("WX_COMMAND_ID", c.to_string());
    }
    if let Some(m) = item.message_type {
        cmd.env("WX_MESSAGE_TYPE", m.to_string());
    }
    if let Some(a) = item.app_message_type {
        cmd.env("WX_APP_MESSAGE_TYPE", a.to_string());
    }
    if let Some(mid) = &item.message_id {
        cmd.env("WX_MESSAGE_ID", mid);
    }
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return HandlerOutcome::Failed(format!("spawn failed: {err}")),
    };
    let pid = child.id();
    let pipe = child.stdin.take();

    // Drive stdin write and child wait concurrently under one timeout (and Ctrl-C)
    // so payloads larger than the OS pipe buffer never deadlock when a handler
    // stalls without reading stdin.
    let run_fut = async {
        let write_fut = async move {
            if let Some(mut pipe) = pipe {
                let _ = pipe.write_all(raw_bytes).await;
                let _ = pipe.shutdown().await;
            }
        };
        let wait_fut = child.wait();
        let (_, status_res) = tokio::join!(write_fut, wait_fut);
        status_res
    };

    let waited = match interrupted {
        Some(ctrl_c) => {
            tokio::select! {
                biased;
                _ = ctrl_c => None,
                timed = tokio::time::timeout(timeout, run_fut) => Some(timed),
            }
        }
        None => Some(tokio::time::timeout(timeout, run_fut).await),
    };

    match waited {
        None => {
            kill_child_group(&mut child, pid).await;
            HandlerOutcome::Interrupted
        }
        Some(Ok(Ok(status))) if status.success() => HandlerOutcome::Success,
        Some(Ok(Ok(status))) => match status.code() {
            Some(code) => HandlerOutcome::Failed(format!("exit status {code}")),
            None => HandlerOutcome::Failed("terminated by signal".to_owned()),
        },
        Some(Ok(Err(err))) => HandlerOutcome::Failed(format!("wait failed: {err}")),
        Some(Err(_)) => {
            kill_child_group(&mut child, pid).await;
            HandlerOutcome::Failed(format!("timed out after {}s", timeout.as_secs()))
        }
    }
}

async fn kill_child_group(child: &mut tokio::process::Child, pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 0) {
        // SAFETY: `child` was spawned with `process_group(0)` so `-pid` targets
        // only this child's own process group while it is still unwaited.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
    let _ = child.kill().await;
    let _ = child.wait().await;
}
