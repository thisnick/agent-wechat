//! `wx messages transfer accept|refuse`, which act on a transfer this account
//! received, and `wx transfers list`, which lists transfers still pending.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Subcommand)]
pub(crate) enum TransferCommand {
    /// Accept the transfer in a message you received. It moves money and is sent once, never again.
    Accept(TransferArgs),
    /// Send back the transfer in a message you received. It is sent once, never again.
    Refuse(TransferArgs),
}

#[derive(Args)]
pub(crate) struct TransferArgs {
    /// Message ID of the transfer, from wx messages list --json (the id field).
    id: String,
    /// Exact server ID of the message, from wx messages list --json (serverId).
    #[arg(long)]
    server_id: String,
    /// Reuse this key when retrying so the daemon applies the request only once. After WeChat refuses the action, pass a new key to try again.
    #[arg(long)]
    idempotency_key: Option<String>,
    /// Return as soon as the work is queued instead of waiting for it.
    #[arg(long)]
    detach: bool,
    /// Seconds to wait for completion; the work keeps running after the wait ends.
    #[arg(long, default_value_t = 30, conflicts_with = "detach")]
    wait: u64,
}

const KIND: &str = "transfer_action";

fn verify(
    r: &Remote,
    operation: &Value,
    args: &TransferArgs,
    action: &str,
    expected_id: Option<&str>,
) -> Result<()> {
    if operation["accountId"].as_str() != Some(r.account()?)
        || operation["kind"] != KIND
        || operation["id"].as_str().is_none_or(str::is_empty)
        || expected_id.is_some_and(|id| operation["id"].as_str() != Some(id))
        || operation["result"]["messageId"].as_str() != Some(args.id.as_str())
        || operation["result"]["serverId"].as_str() != Some(args.server_id.as_str())
        || operation["result"]["action"].as_str() != Some(action)
    {
        return Err(outcome::failure(
            8,
            "transfer_result_unverified",
            "Transfer operation identity could not be verified; inspect the retained receipt before another action",
        ));
    }
    Ok(())
}

/// Submit the action once, keeping a private receipt so a retry with the same
/// key finds the same operation instead of sending again.
pub(crate) async fn run(
    r: &Remote,
    config: &settings::File,
    command: TransferCommand,
) -> Result<Value> {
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
    if args.wait > 900 {
        bail!("wait must be at most 900 seconds");
    }
    let hash = format!(
        "{:x}",
        Sha256::digest(format!("{action}\0{}", args.server_id))
    );
    let key = args.idempotency_key.clone().unwrap_or_else(|| {
        format!(
            "transfer-{action}-{:x}",
            Sha256::digest(format!("{}\0{}", args.id, args.server_id))
        )
    });
    let (path, mut saved) = client_actions::receipt(
        config,
        r,
        &args.id,
        KIND,
        &hash,
        &key,
        Some(&args.server_id),
    )?;
    eprintln!("Transfer receipt: {}", path.display());
    let op = if let Some(id) = saved["operationId"].as_str() {
        r.get(&r.path(&format!("account-operations/{}", encode(id)))?)
            .await?
    } else {
        saved["state"] = json!("submitting");
        client_actions::write_replace(&path, &saved)?;
        let op = r
            .request(
                reqwest::Method::POST,
                &r.path(&format!("messages/{}/transfer/{action}", encode(&args.id)))?,
                Some(json!({"serverId": args.server_id})),
                Some(&key),
            )
            .await
            .with_context(|| {
                format!(
                    "transfer response unavailable; keep the same target and key from receipt {} and inspect the daemon before another action",
                    path.display()
                )
            })?;
        verify(r, &op, &args, action, None)?;
        saved["operationId"] = op["id"].clone();
        saved["state"] = json!("accepted_by_daemon");
        client_actions::write_replace(&path, &saved)?;
        op
    };
    let operation_id = saved["operationId"]
        .as_str()
        .context("invalid transfer operation receipt")?
        .to_owned();
    let wait = if args.detach { 0 } else { args.wait };
    let mut result = wait_operation_checked(r, op, wait, |value| {
        verify(r, value, &args, action, Some(&operation_id))
    })
    .await?;
    result["receiptPath"] = json!(path);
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
