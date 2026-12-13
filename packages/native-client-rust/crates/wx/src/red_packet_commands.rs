//! `wx messages red-packet show|open`, which inspect or open an ordinary red
//! packet through the message that carries it.
use super::*;

#[derive(Subcommand)]
pub(crate) enum RedPacketCommand {
    /// Inspect an ordinary red packet's cover status or receipt details without opening it.
    Show(RedPacketShowArgs),
    /// Open an eligible ordinary red packet. The daemon inspects it first, sends openwxhb at most once when openable, and reports how it ended.
    Open(RedPacketOpenArgs),
}

#[derive(Args)]
pub(crate) struct RedPacketShowArgs {
    /// Message ID of the red packet, from wx messages list --json (the id field).
    id: String,
    /// Fetch receipt totals and claim records directly instead of stopping at the cover check.
    #[arg(long)]
    detail: bool,
    /// Record offset for loading another page of claim records.
    #[arg(long)]
    offset: Option<u32>,
    /// Opaque server timestamp from the previous page's beforeTimestamp, required with --offset.
    #[arg(long)]
    before_timestamp: Option<String>,
    /// Maximum number of claim records to request (1 to 50; defaults to 11).
    #[arg(long)]
    limit: Option<u32>,
}

#[derive(Args)]
pub(crate) struct RedPacketOpenArgs {
    /// Message ID of the red packet, from wx messages list --json (the id field).
    id: String,
}

/// Inspect or open a red packet. `open` exits 8 when the outcome is unknown
/// and 9 when WeChat refused. Running `open` again is safe: the daemon checks
/// the red packet first.
pub(crate) async fn run(r: &Remote, command: RedPacketCommand) -> Result<Value> {
    match command {
        RedPacketCommand::Show(args) => {
            if args.id.is_empty() || args.id.len() > 8192 {
                bail!("invalid red packet message ID");
            }
            let path = query(
                r.path(&format!("messages/{}/red-packet", encode(&args.id)))?,
                &[
                    ("detail", args.detail.then(|| "true".to_owned())),
                    ("offset", args.offset.map(|value| value.to_string())),
                    ("beforeTimestamp", args.before_timestamp),
                    ("limit", args.limit.map(|value| value.to_string())),
                ],
            );
            let response = r
                .response_with_timeout(
                    reqwest::Method::GET,
                    &path,
                    None,
                    None,
                    Duration::from_secs(180),
                )
                .await?;
            let view: wechat_core::RedPacketView =
                serde_json::from_slice(&bounded_bytes(response, 2 * 1024 * 1024).await?)?;
            Ok(serde_json::to_value(view)?)
        }
        RedPacketCommand::Open(args) => {
            if args.id.is_empty() || args.id.len() > 8192 {
                bail!("invalid red packet message ID");
            }
            // Up to three WeChat round trips, each of which WeChat may take long to answer.
            let response = r
                .response_with_timeout(
                    reqwest::Method::POST,
                    &r.path(&format!("messages/{}/red-packet/open", encode(&args.id)))?,
                    None,
                    None,
                    Duration::from_secs(400),
                )
                .await?;
            let result: wechat_core::RedPacketOpenResult =
                serde_json::from_slice(&bounded_bytes(response, 2 * 1024 * 1024).await?)?;
            match result.outcome {
                wechat_core::RedPacketOpenOutcome::Unknown => outcome::set_exit(8),
                wechat_core::RedPacketOpenOutcome::Refused => outcome::set_exit(9),
                wechat_core::RedPacketOpenOutcome::Done
                | wechat_core::RedPacketOpenOutcome::Settled => {}
            }
            Ok(serde_json::to_value(result)?)
        }
    }
}
