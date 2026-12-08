//! `wx messages send <chat> --pat <user> [--pat-message <id>]`: pat a member
//! of a chat through `POST /sends` (`kind: "pat"`). Like other sends it keeps
//! a local receipt, so a retry with the same key never pats twice.
use super::*;
use crate::client_actions::{receipt, wait_resource, write_replace};
use sha2::{Digest, Sha256};

pub(crate) async fn send(
    r: &Remote,
    config: &settings::File,
    request: wechat_core::PatSendRequest,
    key: Option<String>,
    detach: bool,
    wait: u64,
) -> Result<(Value, bool)> {
    let thread = request.thread_id().to_owned();
    request.validate()?;
    let body = serde_json::to_value(&request)?;
    let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&body)?));
    let key = key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let (path, mut saved) = receipt(config, r, &thread, "pat", &hash, &key, None)?;
    eprintln!("Submission receipt: {}", path.display());
    if saved["resourceId"].is_string() {
        let by_key = query(r.path("sends/by-idempotency-key")?, &[("key", Some(key))]);
        let mut value = r.get(&by_key).await?;
        value["receiptPath"] = json!(path);
        return Ok((value, true));
    }
    let result = r
        .request(
            reqwest::Method::POST,
            &r.path("sends")?,
            Some(body),
            Some(&key),
        )
        .await
        .with_context(|| {
            format!(
                "submission response unavailable; inspect original receipt {}",
                path.display()
            )
        })?;
    saved["resourceId"] = result["id"].clone();
    saved["state"] = json!("accepted_by_daemon");
    write_replace(&path, &saved)?;
    let mut result = wait_resource(
        r,
        result,
        crate::wait::Polled::Send,
        if detach { 0 } else { wait },
    )
    .await?;
    result["receiptPath"] = json!(path);
    Ok((result, false))
}
