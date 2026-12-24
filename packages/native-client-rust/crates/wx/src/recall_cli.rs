//! `wx messages recall`: recall one message, or several of one chat at once.
use super::*;
use client_actions::{receipt, write_replace};
use sha2::{Digest, Sha256};

/// Most messages one recall accepts, as in the daemon.
const RECALL_MAX: usize = 100;

#[derive(Args)]
pub(crate) struct RecallArgs {
    /// Message ID from wx messages list --json (the id field). Give up to 100 of the same chat to recall them together.
    #[arg(required = true, num_args = 1.., value_name = "ID")]
    ids: Vec<String>,
    /// Exact server ID of the message, from wx messages list --json (serverId). Repeat it once per message, in the same order.
    #[arg(long, required = true, value_name = "SERVER_ID")]
    server_id: Vec<String>,
    /// Reuse this key when retrying so the daemon applies the request only once.
    #[arg(long)]
    idempotency_key: Option<String>,
    /// Return as soon as the work is queued instead of waiting for it.
    #[arg(long)]
    detach: bool,
    /// Seconds to wait for completion; the work keeps running after the wait ends.
    #[arg(long, default_value_t = 30, conflicts_with = "detach")]
    wait: u64,
}

struct Target {
    message: String,
    server: String,
}

impl Target {
    /// Whether `operation` is this message's recall on the selected account.
    fn check(&self, r: &Remote, operation: &Value, expected_id: Option<&str>) -> Result<()> {
        if operation["accountId"].as_str() != Some(r.account()?)
            || operation["kind"] != "message_recall"
            || operation["id"].as_str().is_none_or(str::is_empty)
            || expected_id.is_some_and(|id| operation["id"].as_str() != Some(id))
            || operation["result"]["messageId"].as_str() != Some(&self.message)
            || operation["result"]["serverId"].as_str() != Some(&self.server)
        {
            return Err(unverified());
        }
        Ok(())
    }
}

fn usage(message: &str) -> anyhow::Error {
    failure(2, "invalid_configuration_or_input", message)
}

fn unverified() -> anyhow::Error {
    failure(
        8,
        "recall_result_unverified",
        "Recall operation identity could not be verified; inspect the retained receipt before another action",
    )
}

fn targets(ids: Vec<String>, server_ids: Vec<String>) -> Result<Vec<Target>> {
    if ids.len() != server_ids.len() {
        return Err(usage(
            "give one --server-id for each message ID, in the same order",
        ));
    }
    if ids.len() > RECALL_MAX {
        return Err(usage(&format!(
            "recall at most {RECALL_MAX} messages at once"
        )));
    }
    let targets: Vec<_> = ids
        .into_iter()
        .zip(server_ids)
        .map(|(message, server)| Target { message, server })
        .collect();
    for (index, target) in targets.iter().enumerate() {
        if target.message.is_empty()
            || target.message.len() > 8192
            || target
                .server
                .parse::<u64>()
                .ok()
                .filter(|value| *value > 0)
                .is_none_or(|value| value.to_string() != target.server)
        {
            bail!("invalid recall message or exact server ID");
        }
        if targets[..index]
            .iter()
            .any(|other| other.message == target.message || other.server == target.server)
        {
            return Err(usage("a message is listed twice"));
        }
    }
    Ok(targets)
}

pub(crate) async fn run(r: &Remote, config: &settings::File, args: RecallArgs) -> Result<Value> {
    let mut targets = targets(args.ids, args.server_id)?;
    if args.wait > 900 {
        bail!("wait must be at most900seconds");
    }
    let wait = if args.detach { 0 } else { args.wait };
    if targets.len() == 1 {
        one(r, config, targets.remove(0), args.idempotency_key, wait).await
    } else {
        several(r, config, &targets, args.idempotency_key, wait).await
    }
}

async fn one(
    r: &Remote,
    config: &settings::File,
    target: Target,
    key: Option<String>,
    wait: u64,
) -> Result<Value> {
    let Target { message, server } = &target;
    let hash = format!("{:x}", Sha256::digest(server.as_bytes()));
    let key = key.unwrap_or_else(|| {
        format!(
            "recall-{:x}",
            Sha256::digest(format!("{message}\0{server}").as_bytes())
        )
    });
    let (path, mut saved) = receipt(
        config,
        r,
        message,
        "message_recall",
        &hash,
        &key,
        Some(server),
    )?;
    eprintln!("Recall receipt: {}", path.display());
    let op = if let Some(id) = saved["operationId"].as_str() {
        r.get(&r.path(&format!("account-operations/{}", encode(id)))?)
            .await?
    } else {
        let route = r.path(&format!("messages/{}/recall", encode(message)))?;
        let op = submit(
            r,
            &path,
            &mut saved,
            &route,
            json!({"serverId":server}),
            &key,
        )
        .await?;
        target.check(r, &op, None)?;
        saved["operationId"] = op["id"].clone();
        saved["state"] = json!("accepted_by_daemon");
        write_replace(&path, &saved)?;
        op
    };
    let operation_id = saved["operationId"]
        .as_str()
        .context("invalid recall operation receipt")?;
    let mut result = wait_operation_checked(r, op, wait, |value| {
        target.check(r, value, Some(operation_id))
    })
    .await?;
    result["receiptPath"] = json!(path);
    Ok(result)
}

/// Explain a recall request that returned no operation. A refusal is final. A
/// message past its recall time left nothing in the daemon, so its receipt goes
/// too and the key can be used again. Anything else may have been submitted.
fn recall_refused(error: anyhow::Error, receipt: &std::path::Path) -> anyhow::Error {
    let described = outcome::describe(&error);
    if described.code == outcome::RECALL_WINDOW_EXPIRED {
        let _ = std::fs::remove_file(receipt);
        return error;
    }
    if matches!(described.exit, 4 | 9) {
        return error;
    }
    error.context(format!(
        "recall response unavailable; keep the same target and key from receipt {} and inspect the daemon before another action",
        receipt.display()
    ))
}

/// Mark the receipt as submitting before the request leaves.
async fn submit(
    r: &Remote,
    path: &std::path::Path,
    saved: &mut Value,
    route: &str,
    body: Value,
    key: &str,
) -> Result<Value> {
    saved["state"] = json!("submitting");
    write_replace(path, saved)?;
    r.request(reqwest::Method::POST, route, Some(body), Some(key))
        .await
        .map_err(|error| recall_refused(error, path))
}

async fn several(
    r: &Remote,
    config: &settings::File,
    targets: &[Target],
    key: Option<String>,
    wait: u64,
) -> Result<Value> {
    let messages: Vec<_> = targets
        .iter()
        .map(|target| json!({"messageId":target.message,"serverId":target.server}))
        .collect();
    let body = json!({ "messages": messages });
    let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&body)?));
    let key = key.unwrap_or_else(|| format!("recall-{hash}"));
    let (path, mut saved) = receipt(
        config,
        r,
        &targets.len().to_string(),
        "message_recall_batch",
        &hash,
        &key,
        None,
    )?;
    eprintln!("Recall receipt: {}", path.display());
    let mut items = Vec::with_capacity(targets.len());
    if let Some(ids) = saved["operationIds"].as_array() {
        for id in ids {
            let id = id.as_str().context("invalid recall operation receipt")?;
            items.push(operation(r, id).await?);
        }
    } else {
        let route = r.path("messages/recall")?;
        let reply = submit(r, &path, &mut saved, &route, body, &key).await?;
        items = reply["items"].as_array().cloned().unwrap_or_default();
    }
    if items.len() != targets.len() {
        return Err(unverified());
    }
    for (index, (target, item)) in targets.iter().zip(&items).enumerate() {
        target.check(r, item, saved["operationIds"][index].as_str())?;
    }
    if saved["operationIds"].is_null() {
        saved["operationIds"] = items.iter().map(|item| item["id"].clone()).collect();
        saved["state"] = json!("accepted_by_daemon");
        write_replace(&path, &saved)?;
    }
    if wait > 0 {
        wait_all(r, targets, &mut items, wait).await?;
    }
    let mut result = json!({ "state": batch_state(&items), "items": items });
    for flag in ["clientWaitExpired", "clientInterrupted"] {
        if result["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item[flag] == true))
        {
            result[flag] = json!(true);
        }
    }
    result["receiptPath"] = json!(path);
    Ok(result)
}

async fn operation(r: &Remote, id: &str) -> Result<Value> {
    r.get(&r.path(&format!("account-operations/{}", encode(id)))?)
        .await
}

/// Wait for every message within one shared limit. The messages of a batch are
/// submitted together, so most have settled when the first one has.
async fn wait_all(r: &Remote, targets: &[Target], items: &mut [Value], wait: u64) -> Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(wait);
    for (index, (target, item)) in targets.iter().zip(items).enumerate() {
        let id = item["id"].as_str().unwrap_or_default().to_owned();
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if index > 0 && wait::is_active_operation(item) {
            if left.is_zero() {
                item["clientWaitExpired"] = json!(true);
                break;
            }
            *item = operation(r, &id).await?;
            target.check(r, item, Some(&id))?;
        }
        let left = left.as_secs().max(1);
        *item = wait_operation_checked(r, item.take(), left, |value| {
            target.check(r, value, Some(&id))
        })
        .await?;
        if item["clientInterrupted"] == true || item["clientWaitExpired"] == true {
            break;
        }
    }
    Ok(())
}

/// How the batch ended as a whole: `needs_review` if any outcome is unknown,
/// `partial` if only some messages were recalled.
fn batch_state(items: &[Value]) -> &'static str {
    let count = |state: &str| items.iter().filter(|item| item["state"] == state).count();
    if items.iter().any(wait::is_active_operation) {
        "running"
    } else if count("succeeded") == items.len() {
        "succeeded"
    } else if count("succeeded") + count("failed") < items.len() {
        "needs_review"
    } else if count("succeeded") == 0 {
        "failed"
    } else {
        "partial"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_batch_state_reports_the_least_certain_message() {
        for (states, expected, exit) in [
            (&["succeeded", "succeeded"][..], "succeeded", 0),
            (&["succeeded", "failed"], "partial", 9),
            (&["failed", "failed"], "failed", 9),
            (&["succeeded", "failed", "needs_review"], "needs_review", 8),
            (&["needs_review", "queued"], "running", 0),
        ] {
            let items: Vec<_> = states.iter().map(|state| json!({"state":state})).collect();
            assert_eq!(batch_state(&items), expected);
            assert_eq!(outcome::result_exit(&json!({"state":expected})), exit);
        }
    }

    #[test]
    fn each_message_needs_its_own_server_id() {
        let list = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect();
        for (ids, servers) in [
            (&["m1", "m2"][..], &["1"][..]),
            (&["m1", "m1"], &["1", "2"]),
            (&["m1", "m2"], &["1", "1"]),
            (&["m1", "m2"], &["1", "02"]),
        ] {
            assert!(targets(list(ids), list(servers)).is_err());
        }
        assert_eq!(
            targets(list(&["m1", "m2"]), list(&["1", "2"]))
                .unwrap()
                .len(),
            2
        );
    }
}
