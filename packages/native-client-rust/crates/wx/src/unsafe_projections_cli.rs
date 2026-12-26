//! Hidden CLI commands for opt-in local message projection and undo
//! (`wx unsafe project message` and `wx unsafe project undo`).

use super::*;
use clap::{Subcommand, ValueEnum};
use std::io::Read;
use wechat_core::{
    MessageDirection, UnsafeMessageProjectionResponse, UnsafeMessageProjectionUndoResponse,
    MAX_UNSAFE_PROJECTION_CONTENT_BYTES, MAX_UNSAFE_PROJECTION_SOURCE_BYTES,
};

/// Message direction flag for `wx unsafe project message`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliProjectionDirection {
    /// Message sent by this account (for example via `wx unsafe rpc`).
    Outgoing,
    /// Message received from another account (for example from an unrecognized push).
    Incoming,
}

impl From<CliProjectionDirection> for MessageDirection {
    fn from(value: CliProjectionDirection) -> Self {
        match value {
            CliProjectionDirection::Outgoing => Self::Outgoing,
            CliProjectionDirection::Incoming => Self::Incoming,
        }
    }
}

#[derive(clap::Args)]
pub(crate) struct ProjectMessageArgs {
    /// Target chat ID (`wxid_...`, `...@chatroom`, `gh_...`, `...@openim`, etc.).
    pub(crate) thread_id: String,
    /// Whether this message is outgoing or incoming.
    #[arg(long, value_enum)]
    pub(crate) direction: CliProjectionDirection,
    /// Sender username (optional for outgoing and 1:1 incoming; required for incoming group messages except type 10000).
    #[arg(long)]
    pub(crate) sender: Option<String>,
    /// Stored WeChat message type (`1, 3, 34, 42, 43, 47, 48, 49, 66, 67, 10000`).
    #[arg(long = "type")]
    pub(crate) message_type: u32,
    /// Non-zero WeChat server message ID (unsigned 64-bit decimal).
    #[arg(long)]
    pub(crate) server_id: String,
    /// Message creation time in Unix seconds (positive integer).
    #[arg(long)]
    pub(crate) create_time: i64,
    /// Read UTF-8 stored message content or XML from a local regular file (recommended; max 4 MiB).
    #[arg(long, value_name = "PATH", group = "content_input")]
    pub(crate) content_file: Option<PathBuf>,
    /// Inline UTF-8 message content or XML (max 4 MiB).
    #[arg(long, value_name = "TEXT", group = "content_input")]
    pub(crate) content: Option<String>,
    /// Chat-list preview summary (max 64 KiB; defaults from content/XML when omitted).
    #[arg(long, default_value = "")]
    pub(crate) summary: String,
    /// Read optional raw `<msgsource>` XML from a local regular file (max 64 KiB).
    #[arg(long, value_name = "PATH", conflicts_with = "source")]
    pub(crate) source_file: Option<PathBuf>,
    /// Optional inline `<msgsource>` XML (max 64 KiB).
    #[arg(long, value_name = "XML", conflicts_with = "source_file")]
    pub(crate) source: Option<String>,
    /// Optional push ID (`push_...`) tying this projection to an unrecognized push for idempotent replays.
    #[arg(long)]
    pub(crate) source_push: Option<String>,
    /// Confirm that you understand local profile writes cannot be undone without a backup once superseded or copied.
    #[arg(long)]
    pub(crate) yes: bool,
}

#[derive(Subcommand)]
pub(crate) enum UnsafeProjectCommand {
    /// UNSUPPORTED: Save one outgoing or incoming message locally into the official profile.
    #[command(
        long_about = "UNSUPPORTED — ADVANCED USE ONLY.\n\n\
Saves one outgoing or incoming message directly into this account's exclusively owned official WeChat profile.\n\n\
Warnings:\n\
- Writes locally to the official profile (origin: unsafe_local, unread: false, no sync cursor move, no downloads or network calls, ignored by OpenClaw).\n\
- Saved items cannot be undone without a backup once real sync supersedes them or another copy/backup of the profile is taken.\n\
- Real WeChat sync always wins over a locally projected row (replacing it even if body, type, or time differ).\n\
- Refuses type 50 (calls), 51, 10002, and any VoIP signaling XML.\n\
- Requires schemaVersion = 1 and allowUnsafeProtocol = true in the daemon's server config\n\
  ($XDG_CONFIG_HOME/agent-wechat/server/config.toml, default ~/.config/agent-wechat/server/config.toml,\n\
  or the file set by --server-config / AGENT_WECHAT_SERVER_CONFIG) and a dedicated token with the unsafe-save scope.\n\
  Refusing the owner token directly prevents accidents, but is not a security boundary against someone\n\
  holding the owner token (which can mint unsafe-save tokens).",
        group(clap::ArgGroup::new("content_input").required(true))
    )]
    Message(Box<ProjectMessageArgs>),
    /// UNSUPPORTED: Undo one active local message projection (never recalls on WeChat).
    #[command(long_about = "UNSUPPORTED — ADVANCED USE ONLY.\n\n\
Removes one active message row previously written by `wx unsafe project message` and repairs the chat summary.\n\n\
Warnings:\n\
- Removes only the local row created by this projection ID; never recalls or deletes a message on WeChat.\n\
- Refuses any row that has already been superseded by real WeChat sync or modified outside unsafe projection.\n\
- Requires schemaVersion = 1 and allowUnsafeProtocol = true in the daemon's server config\n\
  ($XDG_CONFIG_HOME/agent-wechat/server/config.toml, default ~/.config/agent-wechat/server/config.toml,\n\
  or the file set by --server-config / AGENT_WECHAT_SERVER_CONFIG) and a dedicated token with the unsafe-save scope.")]
    Undo {
        /// Unsafe projection ID (`uproj_...`) returned by `wx unsafe project message`.
        projection_id: String,
        /// Confirm that you want to remove this locally projected message row.
        #[arg(long)]
        yes: bool,
    },
}

pub(crate) async fn run_project(
    r: &Remote,
    command: UnsafeProjectCommand,
    output: Output,
) -> Result<Option<Value>> {
    match command {
        UnsafeProjectCommand::Message(args) => {
            let ProjectMessageArgs {
                thread_id,
                direction,
                sender,
                message_type,
                server_id,
                create_time,
                content_file,
                content,
                summary,
                source_file,
                source,
                source_push,
                yes,
            } = *args;
            if !yes {
                return Err(failure(
                    2,
                    "confirmation_required",
                    "Refusing to write to the official profile without --yes. Run `wx unsafe project message --help` to read the warnings first.",
                ));
            }
            let content_text = match (content_file.as_deref(), content) {
                (Some(path), None) => read_utf8_regular_file(
                    path,
                    MAX_UNSAFE_PROJECTION_CONTENT_BYTES,
                    "--content-file",
                )?,
                (None, Some(text)) => {
                    if text.len() > MAX_UNSAFE_PROJECTION_CONTENT_BYTES {
                        return Err(failure(
                            2,
                            "invalid_unsafe_projection",
                            "--content exceeds 4 MiB limit",
                        ));
                    }
                    text
                }
                _ => {
                    return Err(failure(
                        2,
                        "invalid_configuration_or_input",
                        "pass exactly one of --content-file or --content",
                    ));
                }
            };
            let source_text = match (source_file.as_deref(), source) {
                (Some(path), None) => Some(read_utf8_regular_file(
                    path,
                    MAX_UNSAFE_PROJECTION_SOURCE_BYTES,
                    "--source-file",
                )?),
                (None, Some(text)) => {
                    if text.len() > MAX_UNSAFE_PROJECTION_SOURCE_BYTES {
                        return Err(failure(
                            2,
                            "invalid_unsafe_projection",
                            "--source exceeds 64 KiB limit",
                        ));
                    }
                    Some(text)
                }
                (None, None) => None,
                _ => unreachable!("clap conflicts_with prevents both"),
            };

            let mut payload = json!({
                "threadId": thread_id,
                "direction": MessageDirection::from(direction),
                "messageType": message_type,
                "serverId": server_id,
                "createTime": create_time,
                "content": content_text,
                "summary": summary,
            });
            if let Some(sender_id) = sender {
                payload["senderId"] = json!(sender_id);
            }
            if let Some(src) = source_text {
                payload["source"] = json!(src);
            }
            if let Some(push_id) = source_push {
                payload["sourcePushId"] = json!(push_id);
            }
            let route = r.path("unsafe/projections/messages")?;
            let response = r
                .response(reqwest::Method::POST, &route, Some(payload), None)
                .await?;
            let parsed: UnsafeMessageProjectionResponse = response.json().await.map_err(|_| {
                failure(
                    3,
                    "operation_failed",
                    "daemon returned an invalid JSON response for unsafe project message",
                )
            })?;
            if output.is_json() {
                return Ok(Some(serde_json::to_value(&parsed)?));
            }
            let status = if parsed.created {
                "projected"
            } else {
                "already projected (idempotent replay)"
            };
            println!(
                "Projection ID: {}\nMessage ID: {}\nThread: {}\nServer ID: {}\nOrigin: {}\nStatus: {}",
                parsed.projection_id,
                parsed.message_id,
                parsed.thread_id,
                parsed.server_id,
                parsed.origin,
                status
            );
            Ok(None)
        }
        UnsafeProjectCommand::Undo { projection_id, yes } => {
            if !yes {
                return Err(failure(
                    2,
                    "confirmation_required",
                    "Refusing to undo a local projection without --yes. Run `wx unsafe project undo --help` to read the warnings first.",
                ));
            }
            let route = r.path(&format!("unsafe/projections/{}", encode(&projection_id)))?;
            let response = r
                .response(reqwest::Method::DELETE, &route, None, None)
                .await?;
            let parsed: UnsafeMessageProjectionUndoResponse =
                response.json().await.map_err(|_| {
                    failure(
                        3,
                        "operation_failed",
                        "daemon returned an invalid JSON response for unsafe project undo",
                    )
                })?;
            if output.is_json() {
                return Ok(Some(serde_json::to_value(&parsed)?));
            }
            println!(
                "Undid projection {} (deleted: {}, thread: {}, origin: {}).\nNote: this removes only the local row and never recalls a message on WeChat.",
                parsed.projection_id, parsed.deleted, parsed.thread_id, parsed.origin
            );
            Ok(None)
        }
    }
}

fn read_utf8_regular_file(path: &Path, max_bytes: usize, flag: &str) -> Result<String> {
    let file = wechat_platform::OpenOptions::new()
        .read(true)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(path)
        .map_err(|_| {
            failure(
                2,
                "invalid_configuration_or_input",
                &format!("cannot open {flag} (must exist, be readable, and not be a symlink)"),
            )
        })?;
    let meta = file.metadata().map_err(|_| {
        failure(
            2,
            "invalid_configuration_or_input",
            &format!("cannot inspect {flag}"),
        )
    })?;
    if !meta.is_file() {
        return Err(failure(
            2,
            "invalid_configuration_or_input",
            &format!("{flag} must be a regular file"),
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(failure(
            2,
            "invalid_unsafe_projection",
            &format!("{flag} exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    let mut bytes = Vec::new();
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            failure(
                2,
                "invalid_configuration_or_input",
                &format!("cannot read {flag}"),
            )
        })?;
    if bytes.len() > max_bytes {
        return Err(failure(
            2,
            "invalid_unsafe_projection",
            &format!("{flag} exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    String::from_utf8(bytes).map_err(|_| {
        failure(
            2,
            "invalid_unsafe_projection",
            &format!("{flag} must contain valid UTF-8 text"),
        )
    })
}

#[cfg(test)]
#[path = "unsafe_projections_cli_tests.rs"]
mod tests;
