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
use std::time::{Duration, Instant};
use wechat_core::{
    UnsafePushAckOutcome, UnsafePushStreamCaughtUp, UnsafePushStreamEvent, UnsafePushStreamHello,
};
use zeroize::Zeroizing;

#[path = "unsafe_pushes_process.rs"]
mod process;
pub(crate) use process::{invoke_handler_cancellable, HandlerOutcome};

/// Upper bound on exhausted or handled push IDs retained in memory by a long-running listener.
const MAX_TRACKED_PUSH_IDS: usize = 4096;
/// Idle timeout awaiting the next SSE chunk or keepalive (daemon keepalive is 15 s).
pub(crate) const DEFAULT_SSE_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Handshake timeout for opening the SSE stream response headers.
const SSE_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum reconnect attempts in `--once` mode when a stream drops before `caught_up`.
const MAX_ONCE_RECONNECTS: u32 = 3;

pub(crate) struct ListenOptions {
    pub(crate) timeout: Duration,
    pub(crate) max_retries: u32,
    pub(crate) inherit_token_env: bool,
    pub(crate) allow_concurrent: bool,
    pub(crate) once: bool,
    pub(crate) lock_dir: Option<PathBuf>,
    pub(crate) retry_base: Duration,
    pub(crate) idle_timeout: Duration,
}

struct QueuedPush {
    event: UnsafePushStreamEvent,
    attempts: u32,
    next_try: Instant,
    /// Set once the handler exits 0 so retries after a transient ack failure
    /// only retry the idempotent `POST /ack` and never re-run the handler.
    handler_succeeded: bool,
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
    handled: HashSet<String>,
    handled_order: VecDeque<String>,
}

impl ListenState {
    fn mark_exhausted(&mut self, push_id: String) {
        if self.exhausted.insert(push_id.clone()) {
            self.exhausted_order.push_back(push_id);
            while self.exhausted_order.len() > MAX_TRACKED_PUSH_IDS {
                if let Some(oldest) = self.exhausted_order.pop_front() {
                    self.exhausted.remove(&oldest);
                }
            }
        }
    }

    fn mark_handled(&mut self, push_id: String) {
        if self.handled.insert(push_id.clone()) {
            self.handled_order.push_back(push_id);
            while self.handled_order.len() > MAX_TRACKED_PUSH_IDS {
                if let Some(oldest) = self.handled_order.pop_front() {
                    self.handled.remove(&oldest);
                }
            }
        }
    }

    fn already_tracked(&self, push_id: &str) -> bool {
        self.handled.contains(push_id)
            || self.exhausted.contains(push_id)
            || self.retry_map.contains_key(push_id)
            || self
                .ready_queue
                .iter()
                .any(|job| job.event.item.id == push_id)
    }
}

enum SessionEnd {
    Done,
    Interrupted,
    Disconnected {
        caught_up: bool,
        made_progress: bool,
    },
    StreamError(String),
}

enum StepOutcome {
    Continue,
    Interrupted,
}

fn is_fatal_stream_error(code: &str) -> bool {
    matches!(
        code,
        "unsafe_protocol_disabled"
            | "unsafe_read_scope_required"
            | "unauthorized"
            | "forbidden"
            | "account_not_found"
    )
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
    let mut once_caught_up = false;
    let mut once_disconnects = 0u32;

    loop {
        let route = r.path("unsafe/pushes/stream")?;
        let response = tokio::select! {
            biased;
            res = &mut interrupted => {
                res?;
                set_exit(130);
                return Ok(());
            }
            resp = r.response_stream(reqwest::Method::GET, &route, SSE_CONNECT_TIMEOUT) => resp,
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
            SessionEnd::StreamError(code) => {
                if opts.once || is_fatal_stream_error(&code) {
                    let exit = if is_fatal_stream_error(&code) { 4 } else { 3 };
                    return Err(outcome::failure(
                        exit,
                        &code,
                        &format!("unsafe push stream closed with error: {code}"),
                    ));
                }
                if wait_backoff(&mut interrupted, backoff_ms).await? {
                    return Ok(());
                }
                backoff_ms = (backoff_ms * 2).min(30_000);
            }
            SessionEnd::Disconnected {
                caught_up,
                made_progress,
            } => {
                if caught_up {
                    once_caught_up = true;
                }
                if opts.once {
                    if once_caught_up {
                        if matches!(
                            drain_remaining_once(
                                r,
                                &account,
                                command,
                                &opts,
                                output,
                                &mut interrupted,
                                &mut state,
                            )
                            .await?,
                            SessionEnd::Interrupted
                        ) {
                            set_exit(130);
                        }
                        return Ok(());
                    }
                    if made_progress {
                        once_disconnects = 0;
                    } else {
                        once_disconnects += 1;
                    }
                    if once_disconnects > MAX_ONCE_RECONNECTS {
                        return Err(outcome::failure(
                            3,
                            "stream_incomplete",
                            "unsafe push stream ended before caught_up; pending pushes may remain unprocessed",
                        ));
                    }
                }
                let delay = if opts.once {
                    opts.retry_base.as_millis().clamp(10, 5_000) as u64
                } else {
                    backoff_ms
                };
                if wait_backoff(&mut interrupted, delay).await? {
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
    let mut caught_up = false;
    let handled_at_start = state.handled.len();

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
            chunk = tokio::time::timeout(opts.idle_timeout, stream.next()) => chunk,
        };
        let made_progress = state.handled.len() > handled_at_start;
        let Ok(next_chunk) = next_chunk else {
            eprintln!("Unsafe push stream idle timeout; reconnecting");
            return Ok(SessionEnd::Disconnected {
                caught_up,
                made_progress,
            });
        };
        let Some(next_chunk) = next_chunk else {
            if opts.once && caught_up {
                return drain_remaining_once(r, account, command, opts, output, interrupted, state)
                    .await;
            }
            return Ok(SessionEnd::Disconnected {
                caught_up,
                made_progress,
            });
        };
        let Ok(chunk) = next_chunk else {
            return Ok(SessionEnd::Disconnected {
                caught_up,
                made_progress,
            });
        };
        for frame in parser.feed(&chunk)? {
            match frame {
                SseFrame::Hello(hello) => {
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
                    if state.already_tracked(&id) || !seen_in_session.insert(id) {
                        continue;
                    }
                    state.ready_queue.push_back(QueuedPush {
                        event: *push,
                        attempts: 0,
                        next_try: Instant::now(),
                        handler_succeeded: false,
                    });
                }
                SseFrame::Error(code) => {
                    eprintln!("Unsafe push stream closed with error: {code}");
                    return Ok(SessionEnd::StreamError(code));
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
        if job.handler_succeeded {
            eprintln!(
                "Acknowledgment failed for push {push_id} after handler exited 0 ({reason}); \
                 retrying ack only in {}s (retry {}/{}, continuing newer pushes)",
                delay.as_secs_f32(),
                job.attempts,
                opts.max_retries
            );
        } else {
            eprintln!(
                "Handler failed for push {push_id} ({reason}); retrying in {}s \
                 (retry {}/{}, continuing newer pushes)",
                delay.as_secs_f32(),
                job.attempts,
                opts.max_retries
            );
        }
        state.retry_map.insert(push_id, job);
    } else {
        let total_attempts = job.attempts + 1;
        if job.handler_succeeded {
            eprintln!(
                "Push {push_id} exhausted ack retries ({total_attempts} attempt(s); handler exited 0; \
                 last failure: {reason}). Mark handled with `wx unsafe pushes ack {push_id} --outcome handled`."
            );
        } else {
            eprintln!(
                "Push {push_id} exhausted retries ({total_attempts} attempt(s); last failure: {reason}). \
                 Push remains pending and listed; re-run with `wx unsafe pushes replay {push_id} -- <CMD>` \
                 or dismiss with `wx unsafe pushes ack {push_id} --outcome ignored`."
            );
        }
        if output.is_json() {
            println!(
                "{}",
                serde_json::to_string(&json!({
                    "pushId": push_id,
                    "status": "retries_exhausted",
                    "attempts": total_attempts,
                    "handlerSucceeded": job.handler_succeeded,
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
        "unsafe_push_expired" | "unsafe_push_not_found" | "message_recalled"
    )
}

#[allow(clippy::too_many_arguments)]
async fn process_one_push(
    r: &Remote,
    account: &str,
    command: &[String],
    mut job: QueuedPush,
    opts: &ListenOptions,
    output: Output,
    interrupted: &mut crate::ctrl_c::CtrlC,
    state: &mut ListenState,
) -> Result<StepOutcome> {
    let push_id = job.event.item.id.clone();
    if state.handled.contains(&push_id) {
        return Ok(StepOutcome::Continue);
    }
    if !job.handler_succeeded {
        let raw_bytes: Zeroizing<Vec<u8>> = if job.event.payload_omitted {
            match fetch_push_detail(r, &push_id).await {
                Ok(detail) => Zeroizing::new(
                    base64::engine::general_purpose::STANDARD
                        .decode(&detail.payload_base64)
                        .map_err(|_| {
                            anyhow::anyhow!("daemon returned invalid base64 push payload")
                        })?,
                ),
                Err(err) if is_gone_push_error(&err) => {
                    state.mark_handled(push_id.clone());
                    eprintln!(
                        "Warning: skipping push {push_id} because it was evicted, recalled, or removed before fetch."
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
            HandlerOutcome::Interrupted => return Ok(StepOutcome::Interrupted),
            HandlerOutcome::Failed(reason) => {
                schedule_retry_or_exhaust(job, reason, opts, output, state)?;
                return Ok(StepOutcome::Continue);
            }
            HandlerOutcome::Success => {
                job.handler_succeeded = true;
            }
        }
    }

    match ack_push(r, &push_id, UnsafePushAckOutcome::Handled).await {
        Ok(_) => {
            state.mark_handled(push_id.clone());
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
            state.mark_handled(push_id.clone());
            eprintln!(
                "Warning: push {push_id} was evicted, recalled, or removed before acknowledgment completed."
            );
            Ok(StepOutcome::Continue)
        }
        Err(err) => {
            let (exit, code) = outcome::classify(&err);
            if exit == 4 || exit == 2 {
                return Err(err);
            }
            schedule_retry_or_exhaust(job, format!("ack failed ({code})"), opts, output, state)?;
            Ok(StepOutcome::Continue)
        }
    }
}
