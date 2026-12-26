//! Native listeners continue when the webview is hidden. Notifications only read
//! the local API; they never initiate a WeChat lookup or media transfer.
use crate::call_notifications::{listen_calls, open_call_action, CallActionTarget, CallAlertStore};
use crate::{config, Active, Desktop};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager, State};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub struct Notifications {
    pub cancel: CancellationToken,
    focus: Mutex<Option<Focus>>,
    pending: Mutex<Option<Target>>,
    pub(crate) pending_call: Mutex<Option<CallActionTarget>>,
    pub(crate) call_alerts: CallAlertStore,
    status: Mutex<String>,
    last_sound: Mutex<Option<Instant>>,
}

impl Default for Notifications {
    fn default() -> Self {
        Self::new(true, true)
    }
}

impl Notifications {
    pub fn from_config(config: &config::Config) -> Self {
        Self::new(
            config.notifications_enabled,
            config.notification_sound_enabled,
        )
    }

    pub fn new(notifications_enabled: bool, notification_sound_enabled: bool) -> Self {
        let cancel = CancellationToken::new();
        let call_alerts = CallAlertStore::new(
            cancel.clone(),
            notifications_enabled,
            notification_sound_enabled,
        );
        Self {
            cancel,
            focus: Mutex::new(None),
            pending: Mutex::new(None),
            pending_call: Mutex::new(None),
            call_alerts,
            status: Mutex::new(String::new()),
            last_sound: Mutex::new(None),
        }
    }
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Focus {
    connection_id: String,
    account_id: Option<String>,
    thread_id: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    connection_id: String,
    server_id: String,
    account_id: String,
    thread_id: String,
    /// The message that raised the alert, so the window can scroll to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message_id: Option<String>,
    /// Original message's WeChat server ID when this alert is for a due message reminder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reminder_server_id: Option<String>,
}
impl Target {
    pub(crate) fn for_call_decline(
        connection_id: String,
        server_id: String,
        account_id: String,
        thread_id: String,
    ) -> Self {
        Self {
            connection_id,
            server_id,
            account_id,
            thread_id,
            message_id: None,
            reminder_server_id: None,
        }
    }
}
#[cfg(target_os = "macos")]
impl Target {
    /// Whether this alert is for a due message reminder.
    pub(crate) fn is_reminder(&self) -> bool {
        self.reminder_server_id.is_some()
    }
    /// Groups one chat's alerts together in Notification Center.
    pub(crate) fn thread_key(&self) -> String {
        thread_key(&self.connection_id, &self.account_id, &self.thread_id)
    }
}
#[cfg(any(target_os = "macos", test))]
impl Target {
    /// Groups delivered alerts in Notification Center by the thread that delivered
    /// them: ordinary chat alerts group under their chat, while due-reminder alerts
    /// group under the reminders/service delivery chat so opening or marking the
    /// original chat read never dismisses a waiting reminder alert.
    pub(crate) fn alert_thread_key(&self, delivery_thread_id: &str) -> String {
        let group_thread = if self.reminder_server_id.is_some() {
            delivery_thread_id
        } else {
            &self.thread_id
        };
        thread_key(&self.connection_id, &self.account_id, group_thread)
    }
    /// Identifies the alert for one message, so a repeat replaces it.
    pub(crate) fn request_id(&self) -> String {
        if let Some(reminder_server_id) = self.reminder_server_id.as_deref() {
            format!(
                "{}|{}|reminder|{}|{}",
                self.connection_id, self.account_id, self.thread_id, reminder_server_id
            )
        } else {
            format!(
                "{}|{}|{}",
                self.connection_id,
                self.account_id,
                self.message_id.as_deref().unwrap_or(&self.thread_id)
            )
        }
    }
}
#[cfg(any(target_os = "macos", test))]
fn thread_key(connection: &str, account: &str, thread: &str) -> String {
    format!("{connection}|{account}|{thread}")
}
/// What a macOS message alert carries, so a click or reply still works after the app restarts.
#[cfg(target_os = "macos")]
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Payload {
    pub(crate) target: Target,
    /// WeChat's ID of the message, needed to quote it. Reply is offered only with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) server_id: Option<String>,
}
/// Union of macOS alert payloads; message payloads stay untagged for compatibility
/// with delivered alerts persisted across app restarts.
#[cfg(target_os = "macos")]
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum MacPayload {
    Call(CallActionTarget),
    Message(Payload),
}
#[derive(Default, Serialize, Deserialize)]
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
            "Invalid notification state file"
        );
        let ledger: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        ensure!(
            ledger.seen.len() <= 200 && ledger.seen.iter().all(|id| id.len() <= 2048),
            "Invalid notification receipts"
        );
        Ok(ledger)
    }
    fn claim(&mut self, path: &Path, id: &str, cursor: &str) -> Result<bool> {
        if self.seen.iter().any(|prior| prior == id) {
            return Ok(false);
        }
        ensure!(id.len() <= 2048, "Invalid notification message identity");
        self.seen.push_back(id.into());
        while self.seen.len() > 200 {
            self.seen.pop_front();
        }
        self.cursor = cursor.into();
        // Claim before calling the OS: an uncertain result must not duplicate an
        // alert. Only IDs are saved here, never content or access keys.
        config::private_write(path, &serde_json::to_vec(self)?)?;
        Ok(true)
    }
}
pub(crate) fn api(active: &Active, segments: &[&str]) -> Result<reqwest::Url> {
    let mut url = reqwest::Url::parse(&active.connection.endpoint)?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("Invalid hub address"))?
        .clear()
        .extend(segments.iter().copied());
    Ok(url)
}
async fn response(active: &Active, url: reqwest::Url) -> Result<reqwest::Response> {
    let response = tokio::time::timeout(
        Duration::from_secs(15),
        active.http.get(url).bearer_auth(active.key.as_str()).send(),
    )
    .await??;
    Ok(response)
}
pub(crate) async fn get_json(active: &Active, url: reqwest::Url) -> Result<Value> {
    get(active, url).await
}
async fn get(active: &Active, url: reqwest::Url) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut response = response(active, url).await?.error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= 4 * 1024 * 1024,
                "Notification API response exceeds limit"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&bytes)?)
    })
    .await?
}
fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    let value = value[key]
        .as_str()
        .context("Missing notification identity")?;
    ensure!(
        !value.is_empty() && value.len() <= 2048 && !value.chars().any(char::is_control),
        "Invalid notification identity"
    );
    Ok(value)
}
fn live(event: &Value) -> bool {
    event["kind"] == "message.committed"
        && event["data"]["origin"] == "live"
        && event["data"]["direction"] == "incoming"
        && event["createdAt"]
            .as_str()
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .is_some_and(|time| {
                (chrono::Utc::now() - time.with_timezone(&chrono::Utc))
                    .num_seconds()
                    .abs()
                    <= 120
            })
}
#[path = "service_notifications.rs"]
mod service_notifications;
use self::service_notifications::{
    due_reminder_target, is_reminder_or_service_thread, is_reminders_thread,
    is_service_notification_thread, notification_reply_server_id, service_notification_card,
    MSG_TYPE_APP,
};

/// The subtype of a text sent as an app message, as ClawBot sends its replies:
/// `WECHAT_APP_SUBTYPE.TEXT` in `packages/shared`.
const APP_SUBTYPE_TEXT: u64 = 1;

fn preview_in(message: &Value, language: &str) -> Option<String> {
    let label = |key| crate::i18n::text_in(language, key);
    if !message["recall"].is_null() || message["direction"] != "incoming" {
        return None;
    }
    if let Some((_, body)) = service_notification_card(message) {
        return Some(body.unwrap_or_else(|| label("previewServiceNotification")));
    }
    let text = match message["type"].as_u64()? {
        1 => message["body"].as_str()?.to_owned(),
        3 => label("previewPhoto"),
        34 => label("previewVoiceMessage"),
        43 => label("previewVideo"),
        47 => label("previewSticker"),
        // A pat is a system line, which the official client never notifies.
        MSG_TYPE_APP if message["summary"]["kind"] == "pat" => return None,
        MSG_TYPE_APP if message["appMessageType"] == 57 || message["quote"].is_object() => message
            ["body"]
            .as_str()
            .filter(|body| !body.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| label("previewReply")),
        MSG_TYPE_APP if is_service_notification_thread(message) => {
            label("previewServiceNotification")
        }
        MSG_TYPE_APP => match message["appMessageType"].as_u64() {
            Some(APP_SUBTYPE_TEXT) => message["body"]
                .as_str()
                .filter(|body| !body.trim().is_empty())
                .map_or_else(|| label("previewAttachment"), str::to_owned),
            Some(5) => label("previewSharedLink"),
            Some(6) => label("previewFile"),
            _ => label("previewAttachment"),
        },
        _ => return None,
    };
    Some(
        crate::emoji::emoji_text(&text)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(180)
            .collect(),
    )
}
fn group_message(thread: &Value, message: &Value) -> bool {
    thread["kind"] == "group"
        || message["threadId"]
            .as_str()
            .is_some_and(|id| id.ends_with("@chatroom"))
}
fn sender_label(value: &Value, sender: &str) -> Option<String> {
    let name: String = value
        .as_str()?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    (!name.is_empty() && name != sender).then_some(name)
}
fn cached_sender(thread: &Value, message: &Value) -> Option<String> {
    let sender = field(message, "senderId").ok()?;
    let latest = &thread["lastMessage"];
    if latest["senderId"] == sender {
        if let Some(name) = sender_label(&latest["senderName"], sender) {
            return Some(name);
        }
    }
    thread["avatarMembers"]
        .as_array()?
        .iter()
        .find_map(|member| {
            (member["id"] == sender)
                .then(|| sender_label(&member["displayName"], sender))
                .flatten()
        })
}
async fn group_sender(
    active: &Active,
    account: &str,
    thread_id: &str,
    thread: &Value,
    message: &Value,
) -> Option<String> {
    if !group_message(thread, message) {
        return None;
    }
    if let Some(name) = cached_sender(thread, message) {
        return Some(name);
    }
    let sender = field(message, "senderId").ok()?;
    let url = api(
        active,
        &[
            "v1", "accounts", account, "groups", thread_id, "members", sender,
        ],
    )
    .ok()?;
    // Read only the hub's cached member. Missing names must not hold up an alert
    // or start a contact refresh, roster download or other WeChat request.
    let lookup = tokio::time::timeout(Duration::from_secs(1), get(active, url))
        .await
        .ok()?
        .ok()?;
    if lookup["groupId"] != thread_id
        || lookup["username"] != sender
        || lookup["member"]["username"] != sender
    {
        return None;
    }
    sender_label(&lookup["member"]["displayName"], sender)
        .or_else(|| sender_label(&lookup["member"]["roomDisplayName"], sender))
}
#[cfg(test)]
fn notification_heading(
    thread: &Value,
    message: &Value,
    sender: Option<&str>,
) -> (String, Option<String>) {
    notification_heading_in(thread, message, sender, "en")
}
fn notification_heading_in(
    thread: &Value,
    message: &Value,
    sender: Option<&str>,
    language: &str,
) -> (String, Option<String>) {
    if let Some((Some(card_title), _)) = service_notification_card(message) {
        return (card_title, None);
    }
    // A ClawBot without a name of its own comes with its ID instead.
    let bot = thread["id"].as_str().filter(|id| clawbot(id));
    let fallback = if bot.is_some() {
        crate::i18n::text_in(language, "clawBot")
    } else if is_reminders_thread(message) {
        crate::i18n::text_in(language, "reminderNotification")
    } else if is_service_notification_thread(message) {
        crate::i18n::text_in(language, "serviceNotification")
    } else {
        crate::i18n::text_in(language, "newMessage")
    };
    let name: String = thread["displayName"]
        .as_str()
        .filter(|name| !name.trim().is_empty() && Some(*name) != bot)
        .unwrap_or(&fallback)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(100)
        .collect();
    if group_message(thread, message) {
        (
            sender.map_or_else(|| crate::i18n::text_in(language, "member"), str::to_owned),
            Some(name),
        )
    } else {
        (name, None)
    }
}

fn notification_target(
    connection_id: &str,
    server_id: &str,
    account: &str,
    thread_id: &str,
    message_id: &str,
) -> Target {
    Target {
        connection_id: connection_id.into(),
        server_id: server_id.into(),
        account_id: account.into(),
        thread_id: thread_id.into(),
        message_id: Some(message_id.into()),
        reminder_server_id: None,
    }
}
fn notification_target_for_message(
    connection_id: &str,
    server_id: &str,
    account: &str,
    delivery_thread_id: &str,
    delivery_message_id: &str,
    message: &Value,
) -> Target {
    if let Some(reminder) = due_reminder_target(message) {
        return Target {
            connection_id: connection_id.into(),
            server_id: server_id.into(),
            account_id: account.into(),
            thread_id: reminder.thread_id,
            message_id: reminder.message_id,
            reminder_server_id: Some(reminder.server_id),
        };
    }
    notification_target(
        connection_id,
        server_id,
        account,
        delivery_thread_id,
        delivery_message_id,
    )
}
/// Whether this is a WeChat ClawBot chat.
fn clawbot(thread: &str) -> bool {
    thread.ends_with("@weclaw")
}
fn thread_muted_for_alert(thread: &Value, thread_id: &str) -> bool {
    if is_reminder_or_service_thread(thread_id) || clawbot(thread_id) {
        // Built-in reminder and service-notification threads are unfollowed system
        // accounts whose normal profile row reports `muted: null`; suppress only
        // when explicitly muted. A ClawBot may have no contact record yet either.
        thread["muted"].as_bool() == Some(true)
    } else {
        thread["muted"].as_bool() != Some(false)
    }
}
fn muted_or_read(
    thread: &Value,
    delivery_thread_id: &str,
    focus: Option<&Focus>,
    target: &Target,
    reading: bool,
) -> bool {
    thread_muted_for_alert(thread, delivery_thread_id)
        || reading
            && focus.is_some_and(|focus| {
                focus.connection_id == target.connection_id
                    && focus.account_id.as_deref() == Some(target.account_id.as_str())
                    && focus.thread_id.as_deref() == Some(delivery_thread_id)
            })
}
pub fn start(app: tauri::AppHandle) -> Result<()> {
    // Installed while the app launches, so a click that launched it is delivered.
    #[cfg(target_os = "macos")]
    install_macos(&app);
    set_window_focused(&app, is_window_focused(&app));
    let clicked = app.clone();
    app.notification().on_action(move |action| {
        if action.action_id() != "tap" {
            return;
        }
        let Some(notification) = action.notification() else {
            return;
        };
        if let Some(call_target) = notification
            .extra()
            .get("callTarget")
            .and_then(|value| serde_json::from_value::<CallActionTarget>(value.clone()).ok())
        {
            open_call_action(clicked.clone(), call_target);
            return;
        }
        let Some(target) = notification
            .extra()
            .get("target")
            .and_then(|target| serde_json::from_value::<Target>(target.clone()).ok())
        else {
            return;
        };
        open_target(clicked.clone(), target);
    })?;
    tauri::async_runtime::spawn(coordinate(app));
    Ok(())
}
pub(crate) async fn clear_call_alert(desktop: &Desktop, account_id: &str) {
    desktop
        .notifications
        .call_alerts
        .clear_account_alerts(account_id);
}
pub(crate) async fn clear_all_call_alerts(desktop: &Desktop) {
    desktop.notifications.call_alerts.clear_all_alerts();
}
pub(crate) fn dismiss_call_alerts(app: &tauri::AppHandle) {
    let to_clear = app
        .state::<Desktop>()
        .notifications
        .call_alerts
        .take_all_alerts();
    if !to_clear.is_empty() {
        tauri::async_runtime::spawn(async move {
            for alert in to_clear {
                alert.clear();
            }
        });
    }
}
pub(crate) fn set_window_focused(app: &tauri::AppHandle, focused: bool) {
    let desktop = app.state::<Desktop>();
    let to_clear = desktop
        .notifications
        .call_alerts
        .set_window_focused(focused);
    if !to_clear.is_empty() {
        tauri::async_runtime::spawn(async move {
            for alert in to_clear {
                alert.clear();
            }
        });
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos_notifications::set_window_focused(focused);
        if focused {
            crate::macos_notifications::refresh_settings();
        }
    }
}
pub(crate) fn is_window_focused(app: &tauri::AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|window| {
        window.is_visible().unwrap_or(false) && window.is_focused().unwrap_or(false)
    })
}
pub(crate) async fn cached_thread_info(
    active: &Active,
    account: &str,
    thread_id: &str,
) -> (Option<String>, Option<bool>) {
    let Ok(url) = api(active, &["v1", "accounts", account, "threads", thread_id]) else {
        return (None, None);
    };
    let Ok(Ok(thread)) = tokio::time::timeout(Duration::from_secs(1), get(active, url)).await
    else {
        return (None, None);
    };
    let name = thread["displayName"]
        .as_str()
        .map(|name| {
            name.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .filter(|c| !c.is_control())
                .take(100)
                .collect::<String>()
        })
        .filter(|name| !name.is_empty());
    (name, thread["muted"].as_bool())
}
pub(crate) fn open_target(app: tauri::AppHandle, target: Target) {
    tauri::async_runtime::spawn(async move {
        let desktop = app.state::<Desktop>();
        let active = desktop.inner.lock().await.active.clone();
        // A click can arrive before the hub is connected, such as one that launched the
        // app. Keep its target pending: the window takes it once that hub is connected.
        if active.is_some_and(|active| {
            active.connection.id != target.connection_id
                || active.connection.server_id.as_deref() != Some(target.server_id.as_str())
        }) {
            return;
        }
        *desktop.notifications.pending.lock().await = Some(target.clone());
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        let _ = app.emit("desktop-open-thread", target);
    });
}
async fn coordinate(app: tauri::AppHandle) {
    let mut current: Option<Arc<Active>> = None;
    let mut cancel = CancellationToken::new();
    let mut tasks: HashMap<String, tauri::async_runtime::JoinHandle<()>> = HashMap::new();
    let mut call_tasks: HashMap<String, tauri::async_runtime::JoinHandle<()>> = HashMap::new();
    let mut check_at = tokio::time::Instant::now();
    loop {
        let desktop = app.state::<Desktop>();
        if desktop.notifications.cancel.is_cancelled() {
            break;
        }
        let (active, enabled) = {
            let inner = desktop.inner.lock().await;
            (inner.active.clone(), inner.config.notifications_enabled)
        };
        let active = if enabled { active } else { None };
        let unchanged = match (&current, &active) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !unchanged {
            cancel.cancel();
            for (_, task) in tasks.drain() {
                task.abort();
            }
            for (_, task) in call_tasks.drain() {
                task.abort();
            }
            clear_all_call_alerts(&desktop).await;
            current = active;
            cancel = CancellationToken::new();
            check_at = tokio::time::Instant::now();
        }
        if let Some(active) = current
            .as_ref()
            .filter(|_| tokio::time::Instant::now() >= check_at)
        {
            let result = match api(active, &["v1", "accounts"]) {
                Ok(url) => get(active, url).await,
                Err(error) => Err(error),
            };
            if let Ok(page) = result {
                let accounts: Vec<_> = page["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|account| account["authenticated"] == true)
                    .filter_map(|account| account["id"].as_str().map(str::to_owned))
                    .take(64)
                    .collect();
                tasks.retain(|id, task| {
                    if !accounts.contains(id) {
                        task.abort();
                        false
                    } else {
                        !task.inner().is_finished()
                    }
                });
                let mut removed_call_accounts = Vec::new();
                call_tasks.retain(|id, task| {
                    if !accounts.contains(id) {
                        task.abort();
                        removed_call_accounts.push(id.clone());
                        false
                    } else {
                        !task.inner().is_finished()
                    }
                });
                for id in removed_call_accounts {
                    clear_call_alert(&desktop, &id).await;
                }
                for account in accounts {
                    if !tasks.contains_key(&account) {
                        let active = active.clone();
                        let app = app.clone();
                        let child = cancel.child_token();
                        let id = account.clone();
                        let acct = account.clone();
                        tasks.insert(
                            id,
                            tauri::async_runtime::spawn(async move {
                                tokio::select! { _ = child.cancelled() => {}, _ = listen(app, active, acct) => {} }
                            }),
                        );
                    }
                    if !call_tasks.contains_key(&account) {
                        let active = active.clone();
                        let app = app.clone();
                        let child = cancel.child_token();
                        let id = account.clone();
                        call_tasks.insert(
                            id,
                            tauri::async_runtime::spawn(async move {
                                tokio::select! { _ = child.cancelled() => {}, _ = listen_calls(app, active, account) => {} }
                            }),
                        );
                    }
                }
                *desktop.notifications.status.lock().await = listening_status();
            } else {
                *desktop.notifications.status.lock().await = "Waiting for the hub".into();
            }
            check_at = tokio::time::Instant::now() + Duration::from_secs(15);
        } else if current.is_none() {
            *desktop.notifications.status.lock().await = if enabled {
                "Connect to a hub to receive notifications"
            } else {
                "Notifications off"
            }
            .into();
        }
        tokio::select! { _ = desktop.notifications.cancel.cancelled() => break, _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
    }
    cancel.cancel();
    for (_, task) in tasks {
        task.abort();
    }
    for (_, task) in call_tasks {
        task.abort();
    }
    clear_all_call_alerts(&app.state::<Desktop>()).await;
}
/// The status shown while listening, which on macOS also reports alerts or sound
/// disabled in System Settings.
fn listening_status() -> String {
    #[cfg(target_os = "macos")]
    if crate::macos_notifications::available() {
        if crate::macos_notifications::permitted() == Some(false) {
            return "Allow AgentWechat in System Settings > Notifications to see new messages"
                .into();
        }
        if crate::macos_notifications::sound_permitted() == Some(false) {
            return "Allow sound for AgentWechat in System Settings > Notifications to hear alerts"
                .into();
        }
        if let Some(error) = crate::macos_notifications::last_error() {
            return format!("Listening for new messages; the last alert failed: {error}");
        }
    }
    "Listening for new messages".into()
}
async fn tail(active: &Active, account: &str) -> Result<u64> {
    let mut url = api(active, &["v1", "accounts", account, "threads"])?;
    url.query_pairs_mut().append_pair("limit", "1");
    let page = get(active, url).await?;
    Ok(field(&page, "asOfEventCursor")?.parse()?)
}
async fn listen(app: tauri::AppHandle, active: Arc<Active>, account: String) -> Result<()> {
    let server = active
        .connection
        .server_id
        .as_deref()
        .context("Missing hub identity")?;
    let path = app
        .state::<Desktop>()
        .config_file
        .parent()
        .context("Missing settings directory")?
        .join("notifications")
        .join(format!(
            "{:x}.json",
            Sha256::digest(serde_json::to_vec(&(server, &account))?)
        ));
    let mut ledger = Ledger::load(&path)?;
    let mut cursor = None;
    loop {
        // App startup and hub selection begin at the current event boundary.
        // Network reconnects within this listener resume the in-memory cursor.
        if cursor.is_none() {
            match tail(&active, &account).await {
                Ok(tail) => cursor = Some(tail),
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            }
        }
        let mut url = api(&active, &["v1", "accounts", &account, "events", "stream"])?;
        url.query_pairs_mut()
            .append_pair("after", &cursor.unwrap().to_string());
        if let Ok(mut response) = response(&active, url).await {
            if response.status() == reqwest::StatusCode::GONE {
                cursor = None;
            } else if response.status().is_success() {
                let mut parser = Frames::default();
                loop {
                    let chunk =
                        tokio::time::timeout(Duration::from_secs(45), response.chunk()).await;
                    let Ok(Ok(Some(chunk))) = chunk else {
                        break;
                    };
                    let frames = match parser.push(&chunk) {
                        Ok(frames) => frames,
                        Err(_) => {
                            cursor = None;
                            break;
                        }
                    };
                    for frame in frames {
                        if frame.get("error").is_some() {
                            cursor = None;
                            break;
                        }
                        let next = field(&frame, "cursor")?.parse::<u64>()?;
                        if next <= cursor.unwrap_or(0) {
                            continue;
                        }
                        if live(&frame) {
                            let _ =
                                alert(&app, &active, &account, &frame, &mut ledger, &path).await;
                        }
                        cursor = Some(next);
                    }
                    if cursor.is_none() {
                        break;
                    }
                }
            }
        }
        // A transport failure keeps the last received cursor. Only a stream
        // reset response or malformed frame requires a fresh baseline.
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}
async fn alert(
    app: &tauri::AppHandle,
    active: &Arc<Active>,
    account: &str,
    event: &Value,
    ledger: &mut Ledger,
    path: &Path,
) -> Result<()> {
    let id = field(&event["data"], "messageId")?;
    let thread_id = field(&event["data"], "threadId")?;
    let status = get(active, api(active, &["v1", "accounts", account])?).await?;
    if status["authenticated"] != true || status["contactSyncReady"] != true {
        return Ok(());
    }
    let message_url = api(active, &["v1", "accounts", account, "messages", id])?;
    let mut message = None;
    for attempt in 0..3 {
        match get(active, message_url.clone()).await {
            Ok(value) => {
                message = Some(value);
                break;
            }
            Err(error) if attempt == 2 => return Err(error),
            Err(_) => tokio::time::sleep(Duration::from_millis(250)).await,
        }
    }
    let message = message.context("Notification message unavailable")?;
    if message["id"] != id || message["accountId"] != account || message["threadId"] != thread_id {
        bail!("Notification message identity mismatch");
    }
    let language = crate::i18n::language();
    let Some(body) = preview_in(&message, language) else {
        return Ok(());
    };
    let thread = get(
        active,
        api(active, &["v1", "accounts", account, "threads", thread_id])?,
    )
    .await?;
    if thread_muted_for_alert(&thread, thread_id) {
        return Ok(());
    }
    let sender = group_sender(active, account, thread_id, &thread, &message).await;
    let (title, subtitle) = notification_heading_in(&thread, &message, sender.as_deref(), language);
    let server_id = active
        .connection
        .server_id
        .as_deref()
        .context("Missing hub identity")?;
    let target = notification_target_for_message(
        &active.connection.id,
        server_id,
        account,
        thread_id,
        id,
        &message,
    );
    let desktop = app.state::<Desktop>();
    let inner = desktop.inner.lock().await;
    if !inner.config.notifications_for(&target.server_id, account)
        || inner
            .active
            .as_ref()
            .is_none_or(|current| !Arc::ptr_eq(active, current))
    {
        return Ok(());
    }
    let window = app.get_webview_window("main");
    let reading = window.is_some_and(|window| {
        window.is_visible().unwrap_or(false) && window.is_focused().unwrap_or(false)
    });
    if muted_or_read(
        &thread,
        thread_id,
        desktop.notifications.focus.lock().await.as_ref(),
        &target,
        reading,
    ) {
        return Ok(());
    }
    if !ledger.claim(path, id, field(event, "cursor")?)? {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    let body = body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let enabled = inner.config.notification_sound_enabled;
    let sound = sound_due(
        &mut *desktop.notifications.last_sound.lock().await,
        enabled,
        Instant::now(),
    );
    drop(inner);
    let server_id = notification_reply_server_id(&message);
    crate::notification_sound::show(
        app,
        crate::notification_sound::MessageAlert {
            title: &title,
            subtitle: subtitle.as_deref(),
            body: &body,
            delivery_thread_id: thread_id,
            target,
            server_id,
            sound,
        },
    )
    .await?;
    Ok(())
}
#[derive(Default)]
struct Frames {
    pending: Vec<u8>,
    data: Vec<u8>,
}
impl Frames {
    fn push(&mut self, chunk: &[u8]) -> Result<Vec<Value>> {
        ensure!(
            self.pending.len() + chunk.len() <= 1024 * 1024,
            "Notification stream frame exceeds limit"
        );
        self.pending.extend_from_slice(chunk);
        let mut frames = Vec::new();
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let mut line: Vec<_> = self.pending.drain(..=end).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.is_empty() {
                if !self.data.is_empty() {
                    frames.push(serde_json::from_slice(&self.data)?);
                    self.data.clear();
                }
            } else if let Some(data) = line.strip_prefix(b"data:") {
                let data = data.strip_prefix(b" ").unwrap_or(data);
                ensure!(
                    self.data.len() + data.len() < 1024 * 1024,
                    "Notification data exceeds limit"
                );
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                self.data.extend_from_slice(data);
            }
        }
        Ok(frames)
    }
}
#[tauri::command]
pub async fn notifications_context(
    app: tauri::AppHandle,
    state: State<'_, Desktop>,
    focus: Option<Focus>,
) -> Result<(), String> {
    if focus.as_ref().is_some_and(|focus| {
        focus.connection_id.len() > 64
            || focus.account_id.as_ref().is_some_and(|id| id.len() > 2048)
            || focus.thread_id.as_ref().is_some_and(|id| id.len() > 2048)
    }) {
        return Err("Invalid reading context".into());
    }
    #[cfg(target_os = "macos")]
    if let Some(Focus {
        connection_id,
        account_id: Some(account),
        thread_id: Some(thread),
    }) = &focus
    {
        if crate::macos_notifications::available() {
            crate::macos_notifications::clear_thread(&thread_key(connection_id, account, thread));
        }
    }
    *state.notifications.focus.lock().await = focus.clone();
    // Only dismiss OS call alerts when the main window is actually visible and focused:
    // React effects can re-report reading context while the window is hidden or unfocused,
    // which must never cut off an active background OS call ringtone.
    if is_window_focused(&app) {
        if let Some(Focus {
            account_id: Some(account),
            ..
        }) = focus
        {
            clear_call_alert(&state, &account).await;
        }
    }
    Ok(())
}
#[tauri::command]
pub async fn notifications_take_call_action(
    state: State<'_, Desktop>,
    connection_id: Option<String>,
) -> Result<Option<CallActionTarget>, String> {
    let inner = state.inner.lock().await;
    let mut pending = state.notifications.pending_call.lock().await;
    if let (Some(expected), Some(target)) = (connection_id.as_deref(), pending.as_ref()) {
        if target.connection_id != expected {
            return Ok(None);
        }
    }
    Ok(pending.take().filter(|target| {
        inner.active.as_ref().is_some_and(|active| {
            active.connection.id == target.connection_id
                && active.connection.server_id.as_deref() == Some(target.server_id.as_str())
        })
    }))
}
#[tauri::command]
pub async fn notifications_take_target(
    state: State<'_, Desktop>,
    connection_id: Option<String>,
) -> Result<Option<Target>, String> {
    let inner = state.inner.lock().await;
    let mut pending = state.notifications.pending.lock().await;
    // A caller that names its connection leaves another connection's target pending
    // instead of taking and discarding it.
    if let (Some(expected), Some(target)) = (connection_id.as_deref(), pending.as_ref()) {
        if target.connection_id != expected {
            return Ok(None);
        }
    }
    Ok(pending.take().filter(|target| {
        inner.active.as_ref().is_some_and(|active| {
            active.connection.id == target.connection_id
                && active.connection.server_id.as_deref() == Some(target.server_id.as_str())
        })
    }))
}
#[tauri::command]
pub async fn notifications_account_settings(
    state: State<'_, Desktop>,
    connection_id: String,
    server_id: String,
    account_id: String,
    enabled: Option<bool>,
) -> Result<Value, String> {
    let mut inner = state.inner.lock().await;
    if inner.active.as_ref().is_none_or(|active| {
        active.connection.id != connection_id
            || active.connection.server_id.as_deref() != Some(server_id.as_str())
    }) {
        return Err("Hub connection changed; reopen account settings".into());
    }
    if account_id.is_empty()
        || account_id.len() > 128
        || !account_id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return Err("Invalid account identity".into());
    }
    if let Some(enabled) = enabled {
        let mut config = inner.config.clone();
        config
            .set_account_notifications(&server_id, &account_id, enabled)
            .map_err(|error| error.to_string())?;
        config
            .save(&state.config_file)
            .map_err(|_| "Cannot save account notification settings")?;
        let account_enabled = config.account_notifications_enabled(&server_id, &account_id);
        inner.config = config;
        let to_clear = state
            .notifications
            .call_alerts
            .set_account_notifications(&account_id, account_enabled);
        if !to_clear.is_empty() {
            tauri::async_runtime::spawn(async move {
                for alert in to_clear {
                    alert.clear();
                }
            });
        }
    }
    Ok(
        serde_json::json!({ "enabled": inner.config.account_notifications_enabled(&server_id, &account_id), "desktopEnabled": inner.config.notifications_enabled }),
    )
}
#[tauri::command]
pub async fn notifications_enabled(state: State<'_, Desktop>, enabled: bool) -> Result<(), String> {
    let sound_enabled = {
        let mut inner = state.inner.lock().await;
        let mut config = inner.config.clone();
        config.notifications_enabled = enabled;
        config
            .save(&state.config_file)
            .map_err(|_| "Cannot save notification settings")?;
        let sound_enabled = config.notification_sound_enabled;
        inner.config = config;
        sound_enabled
    };
    let to_clear = state
        .notifications
        .call_alerts
        .set_sound_settings(enabled, sound_enabled);
    for alert in to_clear {
        alert.clear();
    }
    Ok(())
}
#[tauri::command]
pub async fn notifications_sound_enabled(
    state: State<'_, Desktop>,
    enabled: bool,
) -> Result<(), String> {
    let notifications_enabled = {
        let mut inner = state.inner.lock().await;
        let mut config = inner.config.clone();
        config.notification_sound_enabled = enabled;
        config
            .save(&state.config_file)
            .map_err(|_| "Cannot save notification sound settings")?;
        let notifications_enabled = config.notifications_enabled;
        inner.config = config;
        notifications_enabled
    };
    let to_clear = state
        .notifications
        .call_alerts
        .set_sound_settings(notifications_enabled, enabled);
    for alert in to_clear {
        alert.clear();
    }
    Ok(())
}
fn sound_due(last: &mut Option<Instant>, enabled: bool, now: Instant) -> bool {
    if !enabled
        || last.is_some_and(|previous| {
            now.saturating_duration_since(previous) < Duration::from_secs(3)
        })
    {
        return false;
    }
    *last = Some(now);
    true
}
pub async fn status(desktop: &Desktop) -> String {
    desktop.notifications.status.lock().await.clone()
}

#[cfg(target_os = "macos")]
impl Payload {
    /// Whether the message can be quoted, which a reply needs.
    pub(crate) fn quotable(&self) -> bool {
        self.server_id.is_some() && self.target.message_id.is_some()
    }
}
/// Routes clicks and actions on macOS alerts to the window and the hub.
#[cfg(target_os = "macos")]
fn install_macos(app: &tauri::AppHandle) {
    use crate::macos_notifications::{self as mac, Action};
    if !mac::available() {
        return;
    }
    let app = app.clone();
    mac::install(
        move |mac::Response {
                  request_id,
                  action,
                  payload,
              }| {
            let Some(payload) = payload
                .as_deref()
                .and_then(|payload| serde_json::from_str::<MacPayload>(payload).ok())
            else {
                return;
            };
            let app = app.clone();
            match (payload, action) {
                (MacPayload::Call(mut call_target), Action::Open | Action::CallOpen) => {
                    call_target.action = "open".into();
                    open_call_action(app, call_target);
                }
                (MacPayload::Call(mut call_target), Action::CallAnswer) => {
                    call_target.action = "answer".into();
                    open_call_action(app, call_target);
                }
                (MacPayload::Call(call_target), Action::CallDecline) => {
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) =
                            crate::call_notifications::decline_call(&app, &call_target).await
                        {
                            let fallback = Payload {
                                target: Target {
                                    connection_id: call_target.connection_id,
                                    server_id: call_target.server_id,
                                    account_id: call_target.account_id,
                                    thread_id: call_target.peer_id,
                                    message_id: None,
                                    reminder_server_id: None,
                                },
                                server_id: None,
                            };
                            action_failed(&request_id, &fallback, "callDeclineFailed", &error);
                        }
                    });
                }
                (MacPayload::Call(_), _) => {}
                (MacPayload::Message(payload), Action::Open) => open_target(app, payload.target),
                (MacPayload::Message(payload), Action::Reply(text)) => {
                    tauri::async_runtime::spawn(async move {
                        match send_reply(&app, &request_id, &payload, &text).await {
                            Err(error) => {
                                action_failed(&request_id, &payload, "replyNotSent", &error)
                            }
                            // Replying means the chat was read, as when replying on a phone.
                            Ok(true) => {
                                if let Err(error) = mark_read(&app, &payload).await {
                                    action_failed(
                                        &request_id,
                                        &payload,
                                        "repliedNotMarkedRead",
                                        &error,
                                    );
                                }
                            }
                            Ok(false) => {}
                        }
                    });
                }
                (MacPayload::Message(payload), Action::MarkRead) => {
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = mark_read(&app, &payload).await {
                            action_failed(&request_id, &payload, "notMarkedRead", &error);
                        }
                    });
                }
                (MacPayload::Message(_), _) => {}
            }
        },
    );
}
/// The idempotency key and body of a quoted reply, or `None` when there is nothing to
/// send or the message cannot be quoted. The key is derived from the alert, so a
/// retried request sends at most once.
#[cfg(target_os = "macos")]
fn reply_request(request_id: &str, payload: &Payload, text: &str) -> Option<(String, Value)> {
    let text = text.trim();
    let server_id = payload.server_id.as_deref()?;
    let message_id = payload.target.message_id.as_deref()?;
    if text.is_empty() {
        return None;
    }
    let key = format!("desktop-reply-{:x}", Sha256::digest(request_id.as_bytes()));
    let mut body = serde_json::json!({ "threadId": payload.target.thread_id, "text": text });
    // A ClawBot takes no quotes, so it gets the text alone.
    if !clawbot(&payload.target.thread_id) {
        body["quote"] = serde_json::json!({ "messageId": message_id, "serverId": server_id });
    }
    Some((key, body))
}
/// Sends a reply typed into an alert as a quote of the alert's message. Returns
/// whether anything was sent.
#[cfg(target_os = "macos")]
async fn send_reply(
    app: &tauri::AppHandle,
    request_id: &str,
    payload: &Payload,
    text: &str,
) -> Result<bool> {
    let Some((key, body)) = reply_request(request_id, payload, text) else {
        return Ok(false);
    };
    let active = connected(app, &payload.target).await?;
    let url = api(
        &active,
        &["v1", "accounts", &payload.target.account_id, "sends"],
    )?;
    if let Some(reason) = post(&active, url, &body, Some(&key)).await? {
        bail!("The hub refused the reply ({reason})");
    }
    Ok(true)
}
/// Whether an incoming message newer than `message_id` is on a newest-first page
/// of a chat's messages: `None` when the page does not reach `message_id`.
#[cfg(target_os = "macos")]
fn newer_incoming(page: &Value, message_id: &str) -> Option<bool> {
    let mut newer = false;
    for message in page["items"].as_array()? {
        if message["id"] == message_id {
            return Some(newer);
        }
        newer |= message["direction"] == "incoming";
    }
    None
}
/// Marks the alert's chat read and clears its alerts, unless an incoming message newer
/// than the alerted one has arrived: the user has not seen it, so the chat stays
/// unread. Returns whether the chat was marked read.
#[cfg(target_os = "macos")]
async fn mark_read(app: &tauri::AppHandle, payload: &Payload) -> Result<bool> {
    let target = &payload.target;
    if target.reminder_server_id.is_some() {
        return Ok(false);
    }
    let Some(message_id) = target.message_id.as_deref() else {
        return Ok(false);
    };
    let active = connected(app, target).await?;
    let thread = [
        "v1",
        "accounts",
        &target.account_id,
        "threads",
        &target.thread_id,
    ];
    // The read-state version changes with every change to the profile, so it is read
    // just before the request; a change in between is a conflict, checked once more.
    for _ in 0..2 {
        let mut url = api(&active, &[&thread[..], &["messages"]].concat())?;
        url.query_pairs_mut().append_pair("limit", "50");
        if newer_incoming(&get(&active, url).await?, message_id) != Some(false) {
            return Ok(false);
        }
        let current = get(&active, api(&active, &thread)?).await?;
        let body = serde_json::json!({ "expectedVersion": field(&current, "readStateVersion")? });
        let url = api(&active, &[&thread[..], &["read-state"]].concat())?;
        match post(&active, url, &body, None).await? {
            None => {
                crate::macos_notifications::clear_thread(&target.thread_key());
                return Ok(true);
            }
            Some(reason) if reason == "read_state_conflict" => continue,
            Some(reason) => bail!("The hub refused it ({reason})"),
        }
    }
    Ok(false)
}
/// Posts JSON to the hub: `Ok(None)` when it accepted the request, `Ok(Some(code))`
/// with the hub's error code when it refused it.
#[cfg(target_os = "macos")]
async fn post(
    active: &Active,
    url: reqwest::Url,
    body: &Value,
    idempotency_key: Option<&str>,
) -> Result<Option<String>> {
    let mut request = active
        .http
        .post(url)
        .bearer_auth(active.key.as_str())
        .json(body);
    if let Some(key) = idempotency_key {
        request = request.header("Idempotency-Key", key);
    }
    let response = tokio::time::timeout(Duration::from_secs(15), request.send())
        .await
        .context("The hub did not answer in time")?
        .context("Cannot reach the hub")?;
    let status = response.status();
    if status.is_success() {
        return Ok(None);
    }
    let reason = response
        .json::<Value>()
        .await
        .ok()
        .and_then(|error| {
            error["error"]["code"]
                .as_str()
                .or(error["error"].as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| status.to_string());
    Ok(Some(reason))
}
/// The connection to the alert's hub, waiting briefly while the app is still
/// connecting, such as when the action launched it.
pub(crate) async fn connected(app: &tauri::AppHandle, target: &Target) -> Result<Arc<Active>> {
    for _ in 0..40 {
        let active = app.state::<Desktop>().inner.lock().await.active.clone();
        match active {
            Some(active)
                if active.connection.id == target.connection_id
                    && active.connection.server_id.as_deref()
                        == Some(target.server_id.as_str()) =>
            {
                return Ok(active)
            }
            Some(_) => bail!("AgentWechat is connected to a different hub"),
            None => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
    bail!("AgentWechat is not connected to the hub")
}
/// Tells the user an action on an alert failed. Clicking it opens the chat.
#[cfg(target_os = "macos")]
/// Posts a failure alert; `title` is a `desktopShell.*` text key.
fn action_failed(request_id: &str, payload: &Payload, title: &str, error: &anyhow::Error) {
    let title = crate::i18n::text(title);
    let failed = Payload {
        target: payload.target.clone(),
        server_id: None,
    };
    let Ok(json) = serde_json::to_string(&failed) else {
        return;
    };
    crate::macos_notifications::post(&crate::macos_notifications::Alert {
        request_id: &format!("{request_id}|failed"),
        thread_key: &payload.target.thread_key(),
        title: &title,
        subtitle: None,
        body: &crate::i18n::text_with("actionFailedBody", &[("error", &error.to_string())]),
        sound: None,
        payload: &json,
        category: crate::macos_notifications::AlertCategory::Message,
    });
}
#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
