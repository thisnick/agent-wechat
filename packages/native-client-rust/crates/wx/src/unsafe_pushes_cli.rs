//! Hidden CLI commands for unrecognized pushes (`wx unsafe pushes ...`) and
//! raw saved-message reading (`wx unsafe message-raw ...`).

use super::*;
use crate::unsafe_cli::{
    encode_hex, validate_out_file_path, write_private_reply, ReplyOutputFormat,
};
use base64::Engine as _;
use clap::{Subcommand, ValueEnum};
use wechat_core::{
    UnsafeMessageRawResponse, UnsafePushAckOutcome, UnsafePushAckResponse,
    UnsafePushDetailResponse, UnsafePushListResponse, UnsafePushState,
};
use zeroize::Zeroizing;

#[path = "unsafe_pushes_runner.rs"]
mod runner;
#[cfg(test)]
use runner::acquire_listener_lock;
pub(crate) use runner::{
    invoke_handler_cancellable, run_listen, HandlerOutcome, ListenOptions, DEFAULT_SSE_IDLE_TIMEOUT,
};

/// Maximum SSE frame buffer size (2 MiB, covering 512 KiB base64 payload + framing).
pub(super) const MAX_SSE_FRAME_BYTES: usize = 2 * 1024 * 1024;
/// Maximum HTTP response size for push detail / raw message reads (8 MiB).
const MAX_RAW_HTTP_BYTES: usize = 8 * 1024 * 1024;
const DEFAULT_HANDLER_TIMEOUT_SECONDS: u64 = 30;
const MAX_HANDLER_TIMEOUT_SECONDS: u64 = 600;
const DEFAULT_MAX_RETRIES: u32 = 5;
const MAX_ALLOWED_RETRIES: u32 = 20;

/// Push state filter flag for `wx unsafe pushes list`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliPushState {
    /// Only unacknowledged pushes awaiting a handler.
    Pending,
    /// Only explicitly acknowledged pushes still kept by retention.
    Handled,
    /// Both pending and acknowledged live inbox pushes.
    All,
}

impl From<CliPushState> for UnsafePushState {
    fn from(value: CliPushState) -> Self {
        match value {
            CliPushState::Pending => Self::Pending,
            CliPushState::Handled => Self::Handled,
            CliPushState::All => Self::All,
        }
    }
}

/// Outcome value for `wx unsafe pushes ack`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliAckOutcome {
    /// Push was handled by the caller (for example via a follow-up RPC).
    Handled,
    /// Push was projected into the local profile.
    Projected,
    /// Push was intentionally ignored.
    Ignored,
}

impl From<CliAckOutcome> for UnsafePushAckOutcome {
    fn from(value: CliAckOutcome) -> Self {
        match value {
            CliAckOutcome::Handled => Self::Handled,
            CliAckOutcome::Projected => Self::Projected,
            CliAckOutcome::Ignored => Self::Ignored,
        }
    }
}

/// Output format for `wx unsafe message-raw`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum RawMessageFormat {
    /// UTF-8 stored text when available (falls back to base64 for binary payloads).
    Text,
    /// Standard base64 encoding of the stored content bytes.
    Base64,
    /// Lowercase hexadecimal encoding of the stored content bytes.
    Hex,
}

#[derive(Subcommand)]
pub(crate) enum UnsafePushesCommand {
    /// UNSUPPORTED: List unrecognized non-call push metadata from the sidecar inbox (never prints raw bytes).
    List {
        /// Filter by state (pending, handled, or all; default pending).
        #[arg(long, value_enum, default_value_t = CliPushState::Pending)]
        state: CliPushState,
        /// Also list read-only pre-switch retained skipped controls.
        #[arg(long)]
        include_retained: bool,
        /// Pagination cursor from a previous listing (`nextCursor`).
        #[arg(long)]
        cursor: Option<String>,
        /// Maximum number of live inbox items to return (1..=512; default 100).
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// UNSUPPORTED: Decrypt and read the raw bytes of one unrecognized push without acknowledging it.
    Get {
        /// Push ID (`push_...` or `retained_...`).
        push_id: String,
        /// Write raw push bytes to a private (0600) file instead of printing to stdout.
        #[arg(long, value_name = "PATH", conflicts_with = "out_format")]
        out_file: Option<PathBuf>,
        /// Encoding used when printing raw bytes to stdout (base64 or hex; default base64).
        #[arg(long, value_enum, default_value_t = ReplyOutputFormat::Base64)]
        out_format: ReplyOutputFormat,
    },
    /// UNSUPPORTED: Explicitly and idempotently mark one unrecognized live push handled.
    Ack {
        /// Live push ID (`push_...`).
        push_id: String,
        /// Outcome to record on the push (handled, projected, or ignored; default handled).
        #[arg(long, value_enum, default_value_t = CliAckOutcome::Handled)]
        outcome: CliAckOutcome,
    },
    /// UNSUPPORTED: Stream unrecognized pushes and run your local program directly for each one (no shell).
    #[command(long_about = "UNSUPPORTED — ADVANCED USE ONLY.\n\n\
Opens the dedicated one-way SSE stream (GET /unsafe/pushes/stream) and executes your local program\n\
directly (never through a shell) for each unacknowledged non-call push, one at a time in arrival order.\n\n\
Behavior:\n\
- Raw push bytes are piped to the program's stdin (closed immediately); non-secret metadata is passed in WX_* env vars.\n\
- AGENT_WECHAT_TOKEN and AGENT_WECHAT_TOKEN_FILE are stripped from the child environment unless --inherit-token-env is set.\n\
- Exit 0 explicitly acknowledges the push (outcome: handled).\n\
- Non-zero exit or timeout does NOT acknowledge; the listener retries with exponential backoff (2s..32s, up to --max-retries)\n\
  while continuing to process newer pushes so one failing push cannot block the queue.\n\
- A push that exhausts retries stays pending and listed; re-run it with `wx unsafe pushes replay <PUSH_ID> -- <CMD>`\n\
  or dismiss it with `wx unsafe pushes ack <PUSH_ID> --outcome ignored`.\n\
- Handlers only see pushes agent-wechat does not handle and can never override built-in processing;\n\
  when a future release learns a push, built-in processing takes over automatically.")]
    Listen {
        /// Per-invocation handler timeout in seconds (1..=600; default 30).
        #[arg(long, default_value_t = DEFAULT_HANDLER_TIMEOUT_SECONDS)]
        timeout: u64,
        /// Maximum retries after an initial handler failure before moving on (0..=20; default 5).
        #[arg(long, default_value_t = DEFAULT_MAX_RETRIES)]
        max_retries: u32,
        /// Keep AGENT_WECHAT_TOKEN and AGENT_WECHAT_TOKEN_FILE in the child handler's environment.
        #[arg(long)]
        inherit_token_env: bool,
        /// Allow running alongside another local `wx unsafe pushes listen` process for the same daemon and account.
        #[arg(long)]
        allow_concurrent: bool,
        /// Process all currently pending pushes (including retries) and exit once caught up.
        #[arg(long)]
        once: bool,
        /// Program and arguments to run directly without a shell (precede with `--`).
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// UNSUPPORTED: Fetch one push and run your local program on it once (no shell), acknowledging on exit 0.
    Replay {
        /// Push ID (`push_...`).
        push_id: String,
        /// Handler timeout in seconds (1..=600; default 30).
        #[arg(long, default_value_t = DEFAULT_HANDLER_TIMEOUT_SECONDS)]
        timeout: u64,
        /// Keep AGENT_WECHAT_TOKEN and AGENT_WECHAT_TOKEN_FILE in the child handler's environment.
        #[arg(long)]
        inherit_token_env: bool,
        /// Program and arguments to run directly without a shell (precede with `--`).
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

pub(crate) async fn run_pushes(
    r: &Remote,
    command: UnsafePushesCommand,
    output: Output,
) -> Result<Option<Value>> {
    match command {
        UnsafePushesCommand::List {
            state,
            include_retained,
            cursor,
            limit,
        } => run_pushes_list(r, state, include_retained, cursor, limit, output).await,
        UnsafePushesCommand::Get {
            push_id,
            out_file,
            out_format,
        } => {
            if let Some(dest) = out_file.as_deref() {
                validate_out_file_path(dest)?;
            }
            let detail = fetch_push_detail(r, &push_id).await?;
            let raw = Zeroizing::new(
                base64::engine::general_purpose::STANDARD
                    .decode(&detail.payload_base64)
                    .map_err(|_| anyhow::anyhow!("daemon returned invalid base64 push payload"))?,
            );
            render_push_detail(&detail, &raw, out_file.as_deref(), out_format, output)?;
            Ok(None)
        }
        UnsafePushesCommand::Ack { push_id, outcome } => {
            let outcome: UnsafePushAckOutcome = outcome.into();
            let acked = ack_push(r, &push_id, outcome).await?;
            if output.is_json() {
                return Ok(Some(serde_json::to_value(&acked)?));
            }
            println!("Push Id: {}", acked.id);
            println!("State: {}", acked.state);
            println!("Outcome: {}", acked.outcome.as_str());
            println!("Acknowledged At: {}", acked.acknowledged_at);
            Ok(None)
        }
        UnsafePushesCommand::Listen {
            timeout,
            max_retries,
            inherit_token_env,
            allow_concurrent,
            once,
            command,
        } => {
            validate_runner_args(timeout, max_retries, &command)?;
            let opts = ListenOptions {
                timeout: Duration::from_secs(timeout),
                max_retries,
                inherit_token_env,
                allow_concurrent,
                once,
                lock_dir: None,
                retry_base: Duration::from_secs(2),
                idle_timeout: DEFAULT_SSE_IDLE_TIMEOUT,
            };
            run_listen(r, &command, opts, output).await?;
            Ok(None)
        }
        UnsafePushesCommand::Replay {
            push_id,
            timeout,
            inherit_token_env,
            command,
        } => run_pushes_replay(r, &push_id, timeout, inherit_token_env, &command, output).await,
    }
}

async fn run_pushes_list(
    r: &Remote,
    state: CliPushState,
    include_retained: bool,
    cursor: Option<String>,
    limit: usize,
    output: Output,
) -> Result<Option<Value>> {
    if limit == 0 || limit > 512 {
        return Err(failure(
            2,
            "invalid_configuration_or_input",
            "--limit must be between 1 and 512",
        ));
    }
    let st: UnsafePushState = state.into();
    let path = query(
        r.path("unsafe/pushes")?,
        &[
            ("state", Some(st.as_str().to_owned())),
            ("cursor", cursor),
            ("limit", Some(limit.to_string())),
            (
                "includeRetained",
                include_retained.then(|| "true".to_owned()),
            ),
        ],
    );
    let value = r.get(&path).await?;
    let parsed: UnsafePushListResponse =
        serde_json::from_value(value.clone()).context("invalid unsafe pushes list response")?;
    if output.is_json() {
        return Ok(Some(value));
    }
    println!(
        "Pending: {}  Evicted: {}  Shown: {}",
        parsed.pending_count,
        parsed.evicted_count,
        parsed.items.len()
    );
    for item in &parsed.items {
        println!(
            "{}  state={}  source={}  stream={}  bytes={}{}{}",
            item.id,
            item.state,
            item.source.as_str(),
            item.stream,
            item.payload_bytes,
            item.command_id
                .map(|c| format!("  cmd={c}"))
                .unwrap_or_default(),
            item.reason
                .as_deref()
                .map(|reason| format!("  reason={reason}"))
                .unwrap_or_default(),
        );
    }
    if let Some(next) = parsed.next_cursor {
        println!("Next Cursor: {next}");
    }
    if parsed.retained_truncated {
        println!(
            "Note: additional pre-switch retained samples were omitted (increase --limit up to 512)."
        );
    }
    Ok(None)
}

async fn run_pushes_replay(
    r: &Remote,
    push_id: &str,
    timeout: u64,
    inherit_token_env: bool,
    command: &[String],
    output: Output,
) -> Result<Option<Value>> {
    validate_runner_args(timeout, 0, command)?;
    let mut interrupted = crate::ctrl_c::CtrlC::register()?;
    if interrupted.check()? {
        set_exit(130);
        return Ok(None);
    }
    let account = r.account()?.to_owned();
    let detail = fetch_push_detail(r, push_id).await?;
    let raw = Zeroizing::new(
        base64::engine::general_purpose::STANDARD
            .decode(&detail.payload_base64)
            .map_err(|_| anyhow::anyhow!("daemon returned invalid base64 push payload"))?,
    );
    let run = invoke_handler_cancellable(
        command,
        &account,
        &detail.item,
        &raw,
        Duration::from_secs(timeout),
        inherit_token_env,
        Some(&mut interrupted),
    )
    .await;
    match run {
        HandlerOutcome::Success => {
            let acked = if detail.item.retained {
                None
            } else {
                Some(ack_push(r, push_id, UnsafePushAckOutcome::Handled).await?)
            };
            if output.is_json() {
                return Ok(Some(json!({
                    "pushId": push_id,
                    "status": "handled",
                    "acknowledged": acked.is_some(),
                })));
            }
            println!("Push Id: {push_id}");
            println!("Handler Exit: 0");
            println!("Acknowledged: {}", acked.is_some());
            Ok(None)
        }
        HandlerOutcome::Interrupted => {
            set_exit(130);
            Ok(None)
        }
        HandlerOutcome::Failed(reason) => Err(failure(
            1,
            "handler_failed",
            &format!("handler failed for push {push_id} ({reason}); push was not acknowledged"),
        )),
    }
}

pub(crate) async fn run_message_raw(
    r: &Remote,
    message_id: &str,
    out_file: Option<&Path>,
    out_format: RawMessageFormat,
    output: Output,
) -> Result<Option<Value>> {
    if let Some(dest) = out_file {
        validate_out_file_path(dest)?;
    }
    let route = r.path(&format!("unsafe/messages/{}/raw", encode(message_id)))?;
    let response = r.response(reqwest::Method::GET, &route, None, None).await?;
    let body = Zeroizing::new(bounded_bytes(response, MAX_RAW_HTTP_BYTES).await?);
    let parsed: UnsafeMessageRawResponse = serde_json::from_slice(&body)
        .map_err(|_| anyhow::anyhow!("invalid raw message response from daemon"))?;
    let raw_bytes: Zeroizing<Vec<u8>> = if let Some(text) = parsed.content_text.as_deref() {
        Zeroizing::new(text.as_bytes().to_vec())
    } else if let Some(b64) = parsed.content_base64.as_deref() {
        Zeroizing::new(
            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|_| anyhow::anyhow!("daemon returned invalid base64 content"))?,
        )
    } else {
        Zeroizing::new(Vec::new())
    };
    if let Some(dest) = out_file {
        write_private_reply(dest, &raw_bytes)?;
        if output.is_json() {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "messageId": parsed.message_id,
                    "threadId": parsed.thread_id,
                    "messageType": parsed.message_type,
                    "localType": parsed.local_type,
                    "serverId": parsed.server_id,
                    "createTime": parsed.create_time,
                    "contentBytes": raw_bytes.len(),
                    "savedContent": dest.display().to_string(),
                }))?
            );
        } else {
            println!("Message Id: {}", parsed.message_id);
            println!("Message Type: {}", parsed.message_type);
            println!("Local Type: {}", parsed.local_type);
            println!("Content Bytes: {}", raw_bytes.len());
            println!("Saved Content: {}", dest.display());
        }
        return Ok(None);
    }
    if output.is_json() {
        let mut value = serde_json::to_value(&parsed)?;
        if let Some(obj) = value.as_object_mut() {
            match out_format {
                RawMessageFormat::Text => {}
                RawMessageFormat::Base64 => {
                    obj.remove("contentText");
                    obj.insert(
                        "contentBase64".to_owned(),
                        json!(
                            base64::engine::general_purpose::STANDARD.encode(raw_bytes.as_slice())
                        ),
                    );
                }
                RawMessageFormat::Hex => {
                    obj.remove("contentText");
                    obj.remove("contentBase64");
                    obj.insert("contentHex".to_owned(), json!(encode_hex(&raw_bytes)));
                }
            }
        }
        return Ok(Some(value));
    }
    println!("Message Id: {}", parsed.message_id);
    if let Some(thread) = &parsed.thread_id {
        println!("Thread Id: {thread}");
    }
    println!("Message Type: {}", parsed.message_type);
    println!("Local Type: {}", parsed.local_type);
    if let Some(sid) = &parsed.server_id {
        println!("Server Id: {sid}");
    }
    println!("Create Time: {}", parsed.create_time);
    match out_format {
        RawMessageFormat::Text => {
            if let Some(text) = &parsed.content_text {
                println!("Content:\n{text}");
            } else if let Some(b64) = &parsed.content_base64 {
                println!("Content (base64): {b64}");
            }
        }
        RawMessageFormat::Base64 => {
            let encoded = Zeroizing::new(
                base64::engine::general_purpose::STANDARD.encode(raw_bytes.as_slice()),
            );
            println!("Content (base64): {}", encoded.as_str());
        }
        RawMessageFormat::Hex => {
            let encoded = Zeroizing::new(encode_hex(&raw_bytes));
            println!("Content (hex): {}", encoded.as_str());
        }
    }
    if let Some(source) = &parsed.source {
        println!("Source:\n{source}");
    }
    Ok(None)
}

fn validate_runner_args(timeout: u64, max_retries: u32, command: &[String]) -> Result<()> {
    if !(1..=MAX_HANDLER_TIMEOUT_SECONDS).contains(&timeout) {
        return Err(failure(
            2,
            "invalid_configuration_or_input",
            "--timeout must be between 1 and 600 seconds",
        ));
    }
    if max_retries > MAX_ALLOWED_RETRIES {
        return Err(failure(
            2,
            "invalid_configuration_or_input",
            "--max-retries must be between 0 and 20",
        ));
    }
    if command.is_empty() || command[0].is_empty() {
        return Err(failure(
            2,
            "invalid_configuration_or_input",
            "handler command must be non-empty (pass `-- <PROGRAM> [ARGS...]`)",
        ));
    }
    Ok(())
}

pub(super) async fn fetch_push_detail(
    r: &Remote,
    push_id: &str,
) -> Result<UnsafePushDetailResponse> {
    let route = r.path(&format!("unsafe/pushes/{}", encode(push_id)))?;
    let response = r.response(reqwest::Method::GET, &route, None, None).await?;
    let body = Zeroizing::new(bounded_bytes(response, MAX_RAW_HTTP_BYTES).await?);
    serde_json::from_slice(&body)
        .map_err(|_| anyhow::anyhow!("invalid unsafe push detail response from daemon"))
}

pub(super) async fn ack_push(
    r: &Remote,
    push_id: &str,
    outcome: UnsafePushAckOutcome,
) -> Result<UnsafePushAckResponse> {
    let route = r.path(&format!("unsafe/pushes/{}/ack", encode(push_id)))?;
    let response = r
        .post(&route, json!({ "outcome": outcome.as_str() }))
        .await?;
    serde_json::from_value(response)
        .map_err(|_| anyhow::anyhow!("invalid unsafe push ack response from daemon"))
}

fn render_push_detail(
    detail: &UnsafePushDetailResponse,
    raw: &[u8],
    out_file: Option<&Path>,
    out_format: ReplyOutputFormat,
    output: Output,
) -> Result<()> {
    if let Some(dest) = out_file {
        write_private_reply(dest, raw)?;
        if output.is_json() {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "id": detail.item.id,
                    "source": detail.item.source,
                    "stream": detail.item.stream,
                    "state": detail.item.state,
                    "payloadBytes": detail.item.payload_bytes,
                    "savedPayload": dest.display().to_string(),
                }))?
            );
        } else {
            println!("Push Id: {}", detail.item.id);
            println!("Source: {}", detail.item.source.as_str());
            println!("Stream: {}", detail.item.stream);
            println!("State: {}", detail.item.state);
            println!("Payload Bytes: {}", detail.item.payload_bytes);
            println!("Saved Payload: {}", dest.display());
        }
        return Ok(());
    }
    let rendered = Zeroizing::new(match out_format {
        ReplyOutputFormat::Base64 => detail.payload_base64.clone(),
        ReplyOutputFormat::Hex => encode_hex(raw),
    });
    if output.is_json() {
        let mut val = serde_json::to_value(&detail.item)?;
        match out_format {
            ReplyOutputFormat::Base64 => val["payloadBase64"] = json!(rendered.as_str()),
            ReplyOutputFormat::Hex => val["payloadHex"] = json!(rendered.as_str()),
        }
        println!("{}", serde_json::to_string_pretty(&val)?);
    } else {
        let label = match out_format {
            ReplyOutputFormat::Base64 => "base64",
            ReplyOutputFormat::Hex => "hex",
        };
        println!("Push Id: {}", detail.item.id);
        println!("Source: {}", detail.item.source.as_str());
        println!("Stream: {}", detail.item.stream);
        println!("State: {}", detail.item.state);
        println!("Payload Bytes: {}", detail.item.payload_bytes);
        println!("Payload ({label}): {}", rendered.as_str());
    }
    Ok(())
}

#[cfg(test)]
#[path = "unsafe_pushes_cli_tests.rs"]
mod tests;
