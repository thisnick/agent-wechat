//! Desktop message webhooks. While the app is running and the setting is on,
//! live incoming messages are POSTed as JSON to the configured HTTP address.
//! Delivery runs off the notification listen loop, retries a few times on
//! failure, and never initiates a WeChat lookup or media transfer.
use crate::{config, Active, Desktop};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};
use tauri::{Manager, State};
use tokio::sync::{mpsc, Mutex};

const MAX_ATTEMPTS: u8 = 3;
const MAX_PENDING: usize = 64;

#[derive(Clone)]
struct Job {
    account: String,
    server_id: String,
    connection_id: String,
    cursor: String,
    message_id: String,
    message: Value,
    attempt: u8,
}

pub struct Webhooks {
    status: Mutex<String>,
    tx: StdMutex<Option<mpsc::Sender<Job>>>,
}

impl Default for Webhooks {
    fn default() -> Self {
        Self {
            status: Mutex::new(String::new()),
            tx: StdMutex::new(None),
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Ledger {
    cursor: String,
    seen: VecDeque<String>,
}

impl Ledger {
    fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        ensure!(
            wechat_platform::private_path(path)? && std::fs::metadata(path)?.len() <= 512 * 1024,
            "Invalid webhook state file"
        );
        let ledger: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        ensure!(
            ledger.seen.len() <= 200 && ledger.seen.iter().all(|id| id.len() <= 2048),
            "Invalid webhook receipts"
        );
        Ok(ledger)
    }

    fn contains(&self, id: &str) -> bool {
        self.seen.iter().any(|prior| prior == id)
    }

    fn record(&mut self, path: &Path, id: &str, cursor: &str) -> Result<()> {
        ensure!(id.len() <= 2048, "Invalid webhook message identity");
        if self.contains(id) {
            return Ok(());
        }
        self.seen.push_back(id.into());
        while self.seen.len() > 200 {
            self.seen.pop_front();
        }
        self.cursor = cursor.into();
        config::private_write(path, &serde_json::to_vec(self)?)?;
        Ok(())
    }
}

fn ledger_path(base: &Path, server: &str, account: &str) -> Result<PathBuf> {
    Ok(base.join("webhooks").join(format!(
        "{:x}.json",
        Sha256::digest(serde_json::to_vec(&(server, account))?)
    )))
}

fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()?)
}

/// Starts the background delivery worker. Safe to call once at app startup.
pub fn start(app: tauri::AppHandle) {
    let (tx, mut rx) = mpsc::channel::<Job>(MAX_PENDING);
    {
        let desktop = app.state::<Desktop>();
        *desktop
            .webhooks
            .tx
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(tx);
    }
    let worker = app.clone();
    tauri::async_runtime::spawn(async move {
        let client = match http_client() {
            Ok(client) => client,
            Err(error) => {
                set_status(&worker, format!("Webhook client unavailable: {error}")).await;
                return;
            }
        };
        while let Some(job) = rx.recv().await {
            deliver_job(&worker, &client, job).await;
        }
    });
}

async fn set_status(app: &tauri::AppHandle, status: impl Into<String>) {
    let desktop = app.state::<Desktop>();
    *desktop.webhooks.status.lock().await = status.into();
}

async fn deliver_job(app: &tauri::AppHandle, client: &reqwest::Client, job: Job) {
    let desktop = app.state::<Desktop>();
    let url = {
        let inner = desktop.inner.lock().await;
        if !inner.config.webhook_active() {
            return;
        }
        let Some(active) = inner.active.as_ref() else {
            return;
        };
        if active.connection.server_id.as_deref() != Some(job.server_id.as_str())
            || active.connection.id != job.connection_id
        {
            return;
        }
        inner.config.webhook_url.clone().unwrap_or_default()
    };
    let Ok(endpoint) = config::webhook_endpoint(&url) else {
        set_status(app, "Webhook URL is invalid").await;
        return;
    };
    let base = match desktop.config_file.parent() {
        Some(path) => path.to_path_buf(),
        None => {
            set_status(app, "Cannot locate webhook state").await;
            return;
        }
    };
    let Ok(path) = ledger_path(&base, &job.server_id, &job.account) else {
        set_status(app, "Cannot locate webhook state").await;
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = wechat_platform::private_dir(parent);
    }
    let mut ledger = match Ledger::load(&path) {
        Ok(ledger) => ledger,
        Err(error) => {
            set_status(app, format!("Cannot read webhook state: {error}")).await;
            return;
        }
    };
    if ledger.contains(&job.message_id) {
        return;
    }
    let body = json!({
        "type": "message.committed",
        "accountId": job.account,
        "connectionId": job.connection_id,
        "serverId": job.server_id,
        "cursor": job.cursor,
        "message": job.message,
        "sentAt": chrono::Utc::now().to_rfc3339(),
    });
    let result = client
        .post(endpoint)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::USER_AGENT, "agent-wechat-desktop-webhook")
        .json(&body)
        .send()
        .await;
    match result {
        Ok(response) if response.status().is_success() => {
            if let Err(error) = ledger.record(&path, &job.message_id, &job.cursor) {
                set_status(
                    app,
                    format!("Delivered, but could not record receipt: {error}"),
                )
                .await;
                return;
            }
            set_status(app, "Last webhook delivery succeeded").await;
        }
        Ok(response) => {
            let status = response.status();
            retry_or_fail(app, job, format!("Webhook responded with {status}")).await;
        }
        Err(error) => {
            retry_or_fail(app, job, format!("Webhook request failed: {error}")).await;
        }
    }
}

async fn retry_or_fail(app: &tauri::AppHandle, mut job: Job, reason: String) {
    if job.attempt + 1 >= MAX_ATTEMPTS {
        set_status(app, format!("Webhook delivery failed: {reason}")).await;
        return;
    }
    job.attempt += 1;
    set_status(
        app,
        format!(
            "Webhook delivery retrying ({}/{}): {reason}",
            job.attempt, MAX_ATTEMPTS
        ),
    )
    .await;
    let delay = Duration::from_secs(2u64.pow(u32::from(job.attempt)));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        let desktop = app.state::<Desktop>();
        let sender = desktop
            .webhooks
            .tx
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(tx) = sender {
            let _ = tx.try_send(job);
        }
    });
}

/// Queues one live incoming message for webhook delivery without blocking the
/// notification listen loop.
pub async fn enqueue(
    app: &tauri::AppHandle,
    active: &Arc<Active>,
    account: &str,
    event: &Value,
    message: &Value,
) {
    let desktop = app.state::<Desktop>();
    let (server_id, connection_id) = {
        let inner = desktop.inner.lock().await;
        if !inner.config.webhook_active()
            || inner
                .active
                .as_ref()
                .is_none_or(|current| !Arc::ptr_eq(active, current))
        {
            return;
        }
        (
            active.connection.server_id.clone().unwrap_or_default(),
            active.connection.id.clone(),
        )
    };
    if server_id.is_empty() {
        return;
    }
    let Some(message_id) = message["id"].as_str().filter(|value| !value.is_empty()) else {
        return;
    };
    if message["accountId"] != account || message["direction"] != "incoming" {
        return;
    }
    let Some(cursor) = event["cursor"].as_str().filter(|value| !value.is_empty()) else {
        return;
    };
    let job = Job {
        account: account.into(),
        server_id,
        connection_id,
        cursor: cursor.into(),
        message_id: message_id.into(),
        message: message.clone(),
        attempt: 0,
    };
    let sender = desktop
        .webhooks
        .tx
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let Some(tx) = sender else {
        *desktop.webhooks.status.lock().await = "Webhook worker is not ready".into();
        return;
    };
    match tx.try_send(job) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Full(_)) => {
            *desktop.webhooks.status.lock().await =
                "Webhook queue is full; newer messages were dropped".into();
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            *desktop.webhooks.status.lock().await = "Webhook worker stopped".into();
        }
    }
}

pub async fn status(desktop: &Desktop) -> String {
    desktop.webhooks.status.lock().await.clone()
}

#[tauri::command]
pub async fn webhook_settings(
    state: State<'_, Desktop>,
    enabled: Option<bool>,
    url: Option<String>,
) -> Result<Value, String> {
    let mut inner = state.inner.lock().await;
    if enabled.is_some() || url.is_some() {
        let mut config = inner.config.clone();
        if let Some(enabled) = enabled {
            config.webhook_enabled = enabled;
        }
        if let Some(url) = url {
            let trimmed = url.trim().to_owned();
            config.webhook_url = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            };
        }
        config.validate().map_err(|error| error.to_string())?;
        config
            .save(&state.config_file)
            .map_err(|_| "Cannot save webhook settings")?;
        inner.config = config;
    }
    Ok(json!({
        "enabled": inner.config.webhook_enabled,
        "url": inner.config.webhook_url,
        "active": inner.config.webhook_active(),
        "status": status(&state).await,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_records_each_message_once() {
        let directory = wechat_platform::private_tempdir("desktop-webhook-ledger-").unwrap();
        let path = directory.path().join("ledger.json");
        let mut ledger = Ledger::default();
        ledger.record(&path, "m1", "1").unwrap();
        ledger.record(&path, "m1", "2").unwrap();
        ledger.record(&path, "m2", "3").unwrap();
        let reloaded = Ledger::load(&path).unwrap();
        assert!(reloaded.contains("m1"));
        assert!(reloaded.contains("m2"));
        assert_eq!(reloaded.seen.len(), 2);
        assert_eq!(reloaded.cursor, "3");
    }

    #[test]
    fn http_client_builds_with_locked_down_policy() {
        assert!(http_client().is_ok());
    }
}
