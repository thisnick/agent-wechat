//! `wx messages send --group-note-title` and `--group-note-join`: start a Group Note or add an
//! entry to one, with a local submission receipt like other sends.
use super::*;
use sha2::{Digest, Sha256};

/// Submit one Group Note send and wait up to `wait` seconds for it. The flag says whether the
/// daemon replayed an earlier send with the same key.
pub(super) async fn send(
    r: &Remote,
    config: &settings::File,
    request: wechat_core::GroupNoteSendRequest,
    key: Option<String>,
    wait: u64,
) -> Result<(Value, bool)> {
    request.validate()?;
    let body = serde_json::to_value(&request)?;
    let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&body)?));
    let key = key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let (path, mut receipt) = client_actions::receipt(
        config,
        r,
        request.destination(),
        "group_note",
        &hash,
        &key,
        None,
    )?;
    eprintln!("Submission receipt: {}", path.display());
    if receipt["resourceId"].is_string() {
        let mut value = r
            .get(&query(
                r.path("sends/by-idempotency-key")?,
                &[("key", Some(key))],
            ))
            .await?;
        value["receiptPath"] = json!(path);
        return Ok((value, true));
    }
    let result = r
        .request(Method::POST, &r.path("sends")?, Some(body), Some(&key))
        .await
        .with_context(|| {
            format!(
                "submission response unavailable; inspect original receipt {}",
                path.display()
            )
        })?;
    receipt["resourceId"] = result["id"].clone();
    receipt["state"] = json!("accepted_by_daemon");
    client_actions::write_replace(&path, &receipt)?;
    let mut result =
        client_actions::wait_resource(r, result, crate::wait::Polled::Send, wait).await?;
    result["receiptPath"] = json!(path);
    Ok((result, false))
}
