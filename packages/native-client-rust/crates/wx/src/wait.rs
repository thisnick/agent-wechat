//! Shared polling helper for daemon operations, media jobs, and message downloads.
use crate::{encode, outcome::set_exit, Remote};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// Polls a daemon resource until it leaves an active state, the wait expires, or Ctrl-C arrives.
pub async fn wait_resource(r: &Remote, mut value: Value, kind: &str, wait: u64) -> Result<Value> {
    let max_wait = if matches!(kind, "media-jobs" | "downloads") {
        3600
    } else {
        900
    };
    if wait > max_wait {
        bail!("wait must be at most{max_wait}seconds");
    }
    if wait == 0 {
        return Ok(value);
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(wait);
    while matches!(
        value["state"].as_str(),
        Some("queued" | "running" | "preparing" | "uploading" | "submitting")
    ) {
        if std::time::Instant::now() >= deadline {
            value["clientWaitExpired"] = json!(true);
            return Ok(value);
        }
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                set_exit(130);
                value["clientInterrupted"] = json!(true);
                return Ok(value);
            }
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }
        let id = value["id"].as_str().context("resource identity missing")?;
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let request_path = r.path(&format!("{kind}/{}", encode(id)))?;
        let next = tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                set_exit(130);
                value["clientInterrupted"] = json!(true);
                return Ok(value);
            }
            next = tokio::time::timeout(remaining, r.get(&request_path)) => next,
        };
        match next {
            Ok(result) => value = result?,
            Err(_) => {
                value["clientWaitExpired"] = json!(true);
                return Ok(value);
            }
        }
    }
    Ok(value)
}
