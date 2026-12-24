//! Sends whose whole request is one JSON body for `POST /sends`: a pat
//! (`--pat <user> [--pat-message <id>]`, `kind: "pat"`), a music card
//! (`--music <url> --title <title>`, `kind: "music"`) or a location pin
//! (`--location <lat,lon> --title <name>`, `kind: "location"`). Like other sends they
//! keep a local receipt, so a retry with the same key never sends twice.
use super::*;
use crate::client_actions::{receipt, wait_resource, write_replace};
use sha2::{Digest, Sha256};

/// One validated send request and the receipt fields that identify it.
pub(crate) struct JsonSend {
    /// The receipt's kind, such as `pat` or `music`.
    kind: &'static str,
    thread: String,
    body: Value,
    key: Option<String>,
}

impl JsonSend {
    pub(crate) fn new(
        kind: &'static str,
        thread: String,
        body: Value,
        key: Option<String>,
    ) -> Self {
        Self {
            kind,
            thread,
            body,
            key,
        }
    }

    /// Submit the request once, or return the earlier send when the receipt for this key
    /// already names one. The flag says whether the daemon replayed an earlier send.
    pub(crate) async fn run(
        self,
        r: &Remote,
        config: &settings::File,
        detach: bool,
        wait: u64,
    ) -> Result<(Value, bool)> {
        let Self {
            kind,
            thread,
            body,
            key,
        } = self;
        let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&body)?));
        let key = key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let (path, mut saved) = receipt(config, r, &thread, kind, &hash, &key, None)?;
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
}
