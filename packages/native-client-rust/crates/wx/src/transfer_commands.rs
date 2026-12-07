//! `wx messages transfer accept|refuse`: act on a transfer this account received.
use super::*;

#[derive(Subcommand)]
pub(crate) enum TransferCommand {
    /// Accept the transfer in a message you received. It moves money: the daemon checks the transfer is still pending, sends the action once, then checks again.
    Accept(TransferArgs),
    /// Send back the transfer in a message you received. The daemon checks the transfer is still pending, sends the action once, then checks again.
    Refuse(TransferArgs),
}

#[derive(Args)]
pub(crate) struct TransferArgs {
    /// Message ID of the transfer, from wx messages list --json (the id field).
    id: String,
    /// Exact server ID of the message, from wx messages list --json (serverId).
    #[arg(long)]
    server_id: String,
}

/// Accept or refuse, and print how it ended. The daemon never sends the action
/// twice; running the command again checks the transfer first.
pub(crate) async fn run(r: &Remote, command: TransferCommand) -> Result<Value> {
    let (action, args) = match command {
        TransferCommand::Accept(args) => ("accept", args),
        TransferCommand::Refuse(args) => ("refuse", args),
    };
    let exact = args
        .server_id
        .parse::<u64>()
        .is_ok_and(|value| value > 0 && value.to_string() == args.server_id);
    if args.id.is_empty() || args.id.len() > 8192 || !exact {
        bail!("invalid transfer message or exact server ID");
    }
    // Up to three WeChat round trips, each of which WeChat may take long to answer.
    let response = r
        .response_with_timeout(
            reqwest::Method::POST,
            &r.path(&format!("messages/{}/transfer/{action}", encode(&args.id)))?,
            Some(json!({"serverId": args.server_id})),
            None,
            Duration::from_secs(400),
        )
        .await?;
    Ok(serde_json::from_slice(&bounded_bytes(response, 1024 * 1024).await?)?)
}

