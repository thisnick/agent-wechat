//! `wx messages transfer accept|refuse`, which act on a transfer this account
//! received, and `wx transfers list`, which lists transfers still pending.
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
    /// Message ID of the transfer, from wx messages list --json or wx transfers list (the id field).
    id: String,
}

/// Accept or refuse, and print how it ended. Exits 8 when the outcome is
/// unknown and 9 when WeChat refused. Running the command again is safe: the
/// daemon checks the transfer first.
pub(crate) async fn run(r: &Remote, command: TransferCommand) -> Result<Value> {
    let (action, args) = match command {
        TransferCommand::Accept(args) => ("accept", args),
        TransferCommand::Refuse(args) => ("refuse", args),
    };
    if args.id.is_empty() || args.id.len() > 8192 {
        bail!("invalid transfer message ID");
    }
    // Up to three WeChat round trips, each of which WeChat may take long to answer.
    let response = r
        .response_with_timeout(
            reqwest::Method::POST,
            &r.path(&format!("messages/{}/transfer/{action}", encode(&args.id)))?,
            None,
            None,
            Duration::from_secs(400),
        )
        .await?;
    let result: Value = serde_json::from_slice(&bounded_bytes(response, 1024 * 1024).await?)?;
    // As for operations: unknown asks for a check (8), a refusal failed (9).
    match result["outcome"].as_str() {
        Some("unknown") => outcome::set_exit(8),
        Some("refused") => outcome::set_exit(9),
        _ => {}
    }
    Ok(result)
}

/// Which transfers to list.
#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum ListDirection {
    /// Transfers this account sent that the other side hasn't accepted yet.
    Sent,
    /// Transfers sent to this account, which it can accept or send back.
    Received,
}

#[derive(Subcommand)]
pub(crate) enum TransfersCommand {
    /// List transfers still waiting for their receiver, newest first, with each transfer's request message.
    List {
        /// Only transfers you sent, or only those sent to you.
        #[arg(long, value_enum)]
        direction: Option<ListDirection>,
    },
}

/// Run `wx transfers`.
pub(crate) async fn transfers(r: &Remote, command: TransfersCommand) -> Result<Value> {
    let TransfersCommand::List { direction } = command;
    let direction = direction.map(|direction| match direction {
        ListDirection::Sent => "sent".to_owned(),
        ListDirection::Received => "received".to_owned(),
    });
    r.get(&query(r.path("transfers")?, &[("direction", direction)]))
        .await
}
