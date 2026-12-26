//! Hidden opt-in unsafe commands (`wx unsafe ...`).
//!
//! Hidden from `wx --help`, shell completions, and the public docs site, while
//! remaining listed with `hidden` in `interfaces/cli/wx.txt` for review.

use super::*;
use base64::Engine as _;
use clap::{Subcommand, ValueEnum};
use std::io::{Read, Write};
use wechat_core::{
    UnsafeRpcBaseRequestMode, UnsafeRpcResponse, UnsafeRpcTransport,
    DEFAULT_UNSAFE_RPC_TIMEOUT_SECONDS,
};
use zeroize::Zeroizing;

/// Maximum decoded request body accepted by `wx unsafe rpc` (512 KiB).
const MAX_BODY_BYTES: usize = 512 * 1024;

/// Reply encoding when printing raw RPC reply bytes to stdout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum ReplyOutputFormat {
    /// Standard base64 encoding.
    Base64,
    /// Lowercase hexadecimal encoding.
    Hex,
}

#[derive(Subcommand)]
pub(crate) enum UnsafeCommand {
    /// UNSUPPORTED: Send a raw authenticated short-link request on the active session with no blocklist.
    #[command(
        long_about = "UNSUPPORTED — ADVANCED USE ONLY.\n\n\
Sends raw bytes directly on your signed-in WeChat short-link session with no blocklist and returns the raw reply.\n\n\
Warnings:\n\
- Messages, posts, setting changes, and payment or financial requests take effect immediately if accepted by WeChat and may trigger account limits or bans.\n\
- Sign-in, session-renewal, or sign-out requests can desynchronize or break your live daemon session (only session cookies are updated, never session keys) and may require a fresh phone login.\n\
- Timed-out or interrupted requests are reported as uncertain (exit 8) and are never retried automatically.\n\
- Request and reply bytes are never logged, stored in the sidecar, or included in error output.\n\
- Requires schemaVersion = 1 and allowUnsafeProtocol = true in the daemon's server config\n\
  ($XDG_CONFIG_HOME/agent-wechat/server/config.toml, default ~/.config/agent-wechat/server/config.toml,\n\
  or the file set by --server-config / AGENT_WECHAT_SERVER_CONFIG) and a dedicated token with the unsafe-rpc scope.\n\
  Refusing the owner token directly prevents accidents, but is not a security boundary against someone\n\
  holding the owner token (which can mint unsafe-rpc tokens).",
        group(clap::ArgGroup::new("body_input").required(true))
    )]
    Rpc {
        /// Non-zero WeChat command number for the authenticated short-link envelope.
        #[arg(long)]
        cgi: u16,
        /// Short-link request path starting with `/` (ASCII printable, no query, fragment or `..`, max 256 bytes).
        #[arg(long)]
        path: String,
        /// Read raw request payload bytes from a local regular file (recommended over inline flags; max 512 KiB).
        #[arg(long, value_name = "PATH", group = "body_input")]
        body_file: Option<PathBuf>,
        /// Standard base64-encoded request payload bytes (max 512 KiB decoded).
        #[arg(long, value_name = "BASE64", group = "body_input")]
        body_base64: Option<String>,
        /// Hexadecimal-encoded request payload bytes (max 512 KiB decoded).
        #[arg(long, value_name = "HEX", group = "body_input")]
        body_hex: Option<String>,
        /// Ask the daemon to build protobuf field 1 (BaseRequest) from the live session and prepend it ahead of the supplied body bytes.
        #[arg(long)]
        prepend_base_request: bool,
        /// Scene number placed inside the prepended BaseRequest (requires --prepend-base-request; default 0).
        #[arg(long, requires = "prepend_base_request")]
        base_request_scene: Option<u32>,
        /// Per-request transport timeout in seconds (1..=60; default 30).
        #[arg(long, default_value_t = DEFAULT_UNSAFE_RPC_TIMEOUT_SECONDS)]
        timeout: u32,
        /// Stable idempotency key preventing accidental duplicate submission (auto-generated if omitted).
        #[arg(long)]
        idempotency_key: Option<String>,
        /// Write raw decrypted reply bytes to a private (0600) file instead of printing them to stdout.
        #[arg(long, value_name = "PATH", conflicts_with = "out_format")]
        out_file: Option<PathBuf>,
        /// Encoding used when printing reply bytes to stdout (base64 or hex; default base64).
        #[arg(long, value_enum, default_value_t = ReplyOutputFormat::Base64)]
        out_format: ReplyOutputFormat,
        /// Confirm that you understand the session, account and financial risks and want to send this raw request.
        #[arg(long)]
        yes: bool,
    },
    /// UNSUPPORTED: Stream, list, inspect, acknowledge, or replay unrecognized non-call pushes from the sidecar inbox.
    #[command(
        subcommand,
        long_about = "UNSUPPORTED — ADVANCED USE ONLY.\n\n\
Stream, inspect, acknowledge, or replay unrecognized non-call pushes captured while allowUnsafeProtocol = true.\n\n\
Boundaries and warnings:\n\
- Raw pushes stay sealed solely in the account sidecar store and are never written to the official profile.\n\
- User handlers only observe pushes agent-wechat does not handle; they can never replace, delay, or veto built-in processing.\n\
- When a later release of agent-wechat learns to handle a push or card subtype, built-in processing takes over automatically and that push no longer reaches user handlers.\n\
- Audio and video call signaling is excluded completely.\n\
- Requires schemaVersion = 1 and allowUnsafeProtocol = true in the daemon's server config\n\
  ($XDG_CONFIG_HOME/agent-wechat/server/config.toml, default ~/.config/agent-wechat/server/config.toml,\n\
  or the file set by --server-config / AGENT_WECHAT_SERVER_CONFIG) and a dedicated token with the unsafe-read scope.\n\
  Refusing the owner token directly prevents accidents, but is not a security boundary against someone\n\
  holding the owner token (which can mint unsafe-read tokens)."
    )]
    Pushes(crate::unsafe_pushes_cli::UnsafePushesCommand),
    /// UNSUPPORTED: Read raw stored XML/content for one saved non-call message.
    #[command(long_about = "UNSUPPORTED — ADVANCED USE ONLY.\n\n\
Read raw stored XML/content and source metadata for one saved non-call message.\n\
Refuses recalled messages, type-50 call records, and VoIP signaling XML.\n\
Requires schemaVersion = 1 and allowUnsafeProtocol = true in the daemon's server config\n\
($XDG_CONFIG_HOME/agent-wechat/server/config.toml, default ~/.config/agent-wechat/server/config.toml,\n\
or the file set by --server-config / AGENT_WECHAT_SERVER_CONFIG) and a dedicated token with the unsafe-read scope.")]
    MessageRaw {
        /// Public message ID to read raw stored content for.
        message_id: String,
        /// Write raw stored content bytes to a private (0600) file instead of printing to stdout.
        #[arg(long, value_name = "PATH", conflicts_with = "out_format")]
        out_file: Option<PathBuf>,
        /// Encoding used when printing raw content to stdout (text, base64 or hex; default text).
        #[arg(long, value_enum, default_value_t = crate::unsafe_pushes_cli::RawMessageFormat::Text)]
        out_format: crate::unsafe_pushes_cli::RawMessageFormat,
    },
    /// UNSUPPORTED: Save or undo a local message projection in the official profile.
    #[command(subcommand)]
    Project(crate::unsafe_projections_cli::UnsafeProjectCommand),
}

/// Maximum daemon HTTP response bytes accepted for `POST /unsafe/rpc`
/// (covers 4 MiB decoded reply + base64 expansion + JSON envelope).
const MAX_HTTP_REPLY_BYTES: usize = 8 * 1024 * 1024;

pub(crate) async fn run(
    r: &Remote,
    command: UnsafeCommand,
    output: Output,
) -> Result<Option<Value>> {
    match command {
        UnsafeCommand::Rpc {
            cgi,
            path,
            body_file,
            body_base64,
            body_hex,
            prepend_base_request,
            base_request_scene,
            timeout,
            idempotency_key,
            out_file,
            out_format,
            yes,
        } => {
            if !yes {
                return Err(failure(
                    2,
                    "confirmation_required",
                    "Refusing to run unsafe raw RPC without --yes. Run `wx unsafe rpc --help` to read the warnings first.",
                ));
            }
            let prepared_out = match out_file.as_deref() {
                Some(dest) => Some((dest, prepare_private_reply(dest)?)),
                None => None,
            };
            let raw_body = read_body_input(
                body_file.as_deref(),
                body_base64.as_deref(),
                body_hex.as_deref(),
            )?;
            let encoded_body = Zeroizing::new(
                base64::engine::general_purpose::STANDARD.encode(raw_body.as_slice()),
            );
            let key = idempotency_key
                .unwrap_or_else(|| format!("wx-unsafe-rpc-{}", uuid::Uuid::new_v4()));
            // Always print before sending so an interrupted or timed-out run never loses the key.
            eprintln!("Idempotency key: {key}");
            let mut payload = json!({
                "transport": UnsafeRpcTransport::Short,
                "cgi": cgi,
                "path": path,
                "bodyBase64": encoded_body.as_str(),
                "baseRequest": if prepend_base_request {
                    UnsafeRpcBaseRequestMode::PrependField1
                } else {
                    UnsafeRpcBaseRequestMode::Caller
                },
                "timeoutSeconds": timeout,
            });
            if let Some(scene) = base_request_scene {
                payload["baseRequestScene"] = json!(scene);
            }
            let route = r.path("unsafe/rpc")?;
            let http_timeout = Duration::from_secs(u64::from(timeout).saturating_mul(2) + 15);
            let parsed = send_rpc_request(r, &route, payload, &key, http_timeout)
                .await
                .map_err(|error| rpc_error(error, &key))?;
            let reply_bytes = Zeroizing::new(
                base64::engine::general_purpose::STANDARD
                    .decode(parsed.reply_base64.as_bytes())
                    .map_err(|_| {
                        rpc_uncertain_error(
                            &key,
                            "the daemon returned a malformed base64 reply after submitting the raw RPC",
                        )
                    })?,
            );
            render_rpc_output(
                &parsed,
                &reply_bytes,
                &key,
                prepared_out,
                out_format,
                output,
            )?;
            Ok(None)
        }
        UnsafeCommand::Pushes(sub) => crate::unsafe_pushes_cli::run_pushes(r, sub, output).await,
        UnsafeCommand::MessageRaw {
            message_id,
            out_file,
            out_format,
        } => {
            crate::unsafe_pushes_cli::run_message_raw(
                r,
                &message_id,
                out_file.as_deref(),
                out_format,
                output,
            )
            .await
        }
        UnsafeCommand::Project(sub) => {
            crate::unsafe_projections_cli::run_project(r, sub, output).await
        }
    }
}

async fn send_rpc_request(
    r: &Remote,
    route: &str,
    payload: Value,
    key: &str,
    http_timeout: Duration,
) -> Result<UnsafeRpcResponse> {
    let response = r
        .response_with_timeout(
            reqwest::Method::POST,
            route,
            Some(payload),
            Some(key),
            http_timeout,
        )
        .await?;
    let bytes = Zeroizing::new(bounded_bytes(response, MAX_HTTP_REPLY_BYTES).await?);
    serde_json::from_slice(&bytes).map_err(|_| {
        rpc_uncertain_error(
            key,
            "the daemon returned a malformed response after submitting the raw RPC",
        )
    })
}

fn rpc_uncertain_error(key: &str, detail: &str) -> anyhow::Error {
    crate::outcome::failure_with_next(
        8,
        "unsafe_rpc_uncertain",
        format!("{detail} (idempotency key: {key}); do not retry blindly with a new key"),
        false,
        Vec::new(),
    )
}

/// Map post-connect transport drops, timeouts, proxy 5xx errors and malformed
/// daemon responses to exit 8 (`unsafe_rpc_uncertain`, `retryable: false`),
/// citing the idempotency key and never echoing payload bytes.
fn rpc_error(error: anyhow::Error, key: &str) -> anyhow::Error {
    let described = crate::outcome::describe(&error);
    if described.code == "unsafe_rpc_uncertain" {
        return crate::outcome::failure_with_next(
            8,
            "unsafe_rpc_uncertain",
            format!(
                "the raw RPC may have been submitted (idempotency key: {key}); \
                 do not retry blindly with a new key"
            ),
            false,
            Vec::new(),
        );
    }
    let unanswered = error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<reqwest::Error>())
        .any(|cause| !cause.is_connect() && !cause.is_builder())
        || error
            .chain()
            .any(|cause| cause.downcast_ref::<serde_json::Error>().is_some())
        || described.code == "operation_failed";
    let from_proxy = (described.exit, described.code.as_str()) == (3, "request_failed");
    if !unanswered && !from_proxy {
        return error;
    }
    crate::outcome::failure_with_next(
        8,
        "unsafe_rpc_uncertain",
        format!(
            "the raw RPC may have been submitted before the daemon reply was received \
             (idempotency key: {key}); do not retry blindly with a new key"
        ),
        false,
        Vec::new(),
    )
}

fn render_rpc_output(
    parsed: &UnsafeRpcResponse,
    reply_bytes: &[u8],
    key: &str,
    prepared_out: Option<(&Path, tempfile::NamedTempFile)>,
    out_format: ReplyOutputFormat,
    output: Output,
) -> Result<()> {
    if let Some((dest, temp)) = prepared_out {
        finish_private_reply(temp, dest, reply_bytes, key)?;
        if output.is_json() {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "idempotencyKey": key,
                    "transport": parsed.transport,
                    "cgi": parsed.cgi,
                    "path": parsed.path,
                    "replyBytes": parsed.reply_bytes,
                    "cookieUpdated": parsed.cookie_updated,
                    "savedReply": dest.display().to_string(),
                }))?
            );
        } else {
            println!("Transport: short");
            println!("CGI: {}", parsed.cgi);
            println!("Path: {}", parsed.path);
            println!("Reply Bytes: {}", parsed.reply_bytes);
            println!("Cookie Updated: {}", parsed.cookie_updated);
            println!("Saved Reply: {}", dest.display());
        }
        return Ok(());
    }
    let rendered = Zeroizing::new(match out_format {
        ReplyOutputFormat::Base64 => parsed.reply_base64.clone(),
        ReplyOutputFormat::Hex => encode_hex(reply_bytes),
    });
    if output.is_json() {
        let mut out = json!({
            "idempotencyKey": key,
            "transport": parsed.transport,
            "cgi": parsed.cgi,
            "path": parsed.path,
            "replyBytes": parsed.reply_bytes,
            "cookieUpdated": parsed.cookie_updated,
        });
        match out_format {
            ReplyOutputFormat::Base64 => out["replyBase64"] = json!(rendered.as_str()),
            ReplyOutputFormat::Hex => out["replyHex"] = json!(rendered.as_str()),
        }
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        let label = match out_format {
            ReplyOutputFormat::Base64 => "base64",
            ReplyOutputFormat::Hex => "hex",
        };
        println!("Transport: short");
        println!("CGI: {}", parsed.cgi);
        println!("Path: {}", parsed.path);
        println!("Reply Bytes: {}", parsed.reply_bytes);
        println!("Cookie Updated: {}", parsed.cookie_updated);
        println!("Reply ({label}): {}", rendered.as_str());
    }
    Ok(())
}

fn read_body_input(
    body_file: Option<&Path>,
    body_base64: Option<&str>,
    body_hex: Option<&str>,
) -> Result<Zeroizing<Vec<u8>>> {
    if let Some(path) = body_file {
        let file = wechat_platform::OpenOptions::new()
            .read(true)
            .custom_flags(wechat_platform::NOFOLLOW)
            .open(path)
            .map_err(|_| {
                failure(
                    2,
                    "invalid_configuration_or_input",
                    "cannot open --body-file (must exist, be readable, and not be a symlink)",
                )
            })?;
        let meta = file.metadata().map_err(|_| {
            failure(
                2,
                "invalid_configuration_or_input",
                "cannot inspect --body-file",
            )
        })?;
        if !meta.is_file() {
            return Err(failure(
                2,
                "invalid_raw_rpc_body",
                "--body-file must be a regular file",
            ));
        }
        if meta.len() > MAX_BODY_BYTES as u64 {
            return Err(failure(
                2,
                "invalid_raw_rpc_body",
                "--body-file exceeds maximum size of 512 KiB",
            ));
        }
        let mut bytes = Zeroizing::new(Vec::new());
        file.take(MAX_BODY_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| {
                failure(
                    2,
                    "invalid_configuration_or_input",
                    "cannot read --body-file",
                )
            })?;
        if bytes.len() > MAX_BODY_BYTES {
            return Err(failure(
                2,
                "invalid_raw_rpc_body",
                "--body-file exceeds maximum size of 512 KiB",
            ));
        }
        return Ok(bytes);
    }
    if let Some(raw_b64) = body_base64 {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(raw_b64.trim().as_bytes())
            .map_err(|_| {
                failure(
                    2,
                    "invalid_raw_rpc_body",
                    "--body-base64 must be valid standard base64",
                )
            })?;
        let decoded = Zeroizing::new(decoded);
        if decoded.len() > MAX_BODY_BYTES {
            return Err(failure(
                2,
                "invalid_raw_rpc_body",
                "--body-base64 exceeds maximum decoded size of 512 KiB",
            ));
        }
        return Ok(decoded);
    }
    if let Some(raw_hex) = body_hex {
        let decoded = decode_hex(raw_hex.trim())?;
        if decoded.len() > MAX_BODY_BYTES {
            return Err(failure(
                2,
                "invalid_raw_rpc_body",
                "--body-hex exceeds maximum decoded size of 512 KiB",
            ));
        }
        return Ok(decoded);
    }
    Err(failure(
        2,
        "invalid_raw_rpc_body",
        "supply one of --body-file, --body-base64 or --body-hex",
    ))
}

fn decode_hex(input: &str) -> Result<Zeroizing<Vec<u8>>> {
    let clean = input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))
        .unwrap_or(input);
    if !clean.len().is_multiple_of(2) {
        return Err(failure(
            2,
            "invalid_raw_rpc_body",
            "--body-hex must have an even number of hexadecimal digits",
        ));
    }
    let mut out = Zeroizing::new(Vec::with_capacity(clean.len() / 2));
    for pair in clean.as_bytes().chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(failure(
            2,
            "invalid_raw_rpc_body",
            "--body-hex contains a non-hexadecimal character",
        )),
    }
}

pub(crate) fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn out_file_parent(path: &Path) -> Result<&Path> {
    if path.as_os_str().is_empty() || path.file_name().is_none() {
        return Err(failure(
            2,
            "invalid_configuration_or_input",
            "--out-file must name a file path",
        ));
    }
    Ok(path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new(".")))
}

pub(crate) fn validate_out_file_path(path: &Path) -> Result<()> {
    let parent = out_file_parent(path)?;
    let parent_meta = std::fs::metadata(parent).map_err(|_| {
        failure(
            2,
            "invalid_configuration_or_input",
            "--out-file parent directory does not exist or is not accessible",
        )
    })?;
    if !parent_meta.is_dir() {
        return Err(failure(
            2,
            "invalid_configuration_or_input",
            "--out-file parent path is not a directory",
        ));
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => Err(failure(
            2,
            "invalid_configuration_or_input",
            "--out-file must be a regular file and not a symlink or directory",
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(failure(
            2,
            "invalid_configuration_or_input",
            "cannot inspect --out-file destination",
        )),
    }
}

fn prepare_private_reply(path: &Path) -> Result<tempfile::NamedTempFile> {
    validate_out_file_path(path)?;
    let parent = out_file_parent(path)?;
    wechat_platform::private_tempfile_in(parent, ".wx-unsafe-rpc-").map_err(|_| {
        failure(
            2,
            "invalid_configuration_or_input",
            "cannot create private temporary file in --out-file directory",
        )
    })
}

pub(crate) fn write_private_reply(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temp = prepare_private_reply(path)?;
    temp.write_all(bytes).map_err(|_| {
        failure(
            2,
            "invalid_configuration_or_input",
            "cannot write --out-file",
        )
    })?;
    temp.as_file().sync_all().map_err(|_| {
        failure(
            2,
            "invalid_configuration_or_input",
            "cannot sync --out-file",
        )
    })?;
    temp.persist(path).map_err(|_| {
        failure(
            2,
            "invalid_configuration_or_input",
            "cannot save --out-file",
        )
    })?;
    Ok(())
}

fn finish_private_reply(
    mut temp: tempfile::NamedTempFile,
    path: &Path,
    bytes: &[u8],
    key: &str,
) -> Result<()> {
    let post_submit_err = |stage: &str, kept: Option<&Path>| {
        let saved_note = match kept {
            Some(saved) => format!("; reply bytes were kept at {}", saved.display()),
            None => String::new(),
        };
        crate::outcome::failure_with_next(
            8,
            "unsafe_rpc_output_write_failed",
            format!(
                "the raw RPC completed on WeChat (idempotency key: {key}), \
                 but saving the reply to --out-file failed ({stage}){saved_note}; \
                 do not retry with a new key"
            ),
            false,
            Vec::new(),
        )
    };
    temp.write_all(bytes)
        .map_err(|_| post_submit_err("write failed", None))?;
    temp.as_file()
        .sync_all()
        .map_err(|_| post_submit_err("sync failed", None))?;
    if validate_out_file_path(path).is_err() {
        let kept = temp.keep().ok().map(|(_, p)| p);
        return Err(post_submit_err("destination changed", kept.as_deref()));
    }
    if let Err(err) = temp.persist(path) {
        let kept = err.file.keep().ok().map(|(_, p)| p);
        return Err(post_submit_err("persist failed", kept.as_deref()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "unsafe_cli_tests.rs"]
mod tests;
