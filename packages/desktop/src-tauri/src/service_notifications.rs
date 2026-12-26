//! Structured formatting helpers for incoming reminder and service-notification
//! cards (`gh_245d55d57927`, `notifymessage`, `notification_messages`).
use serde::Deserialize;
use serde_json::Value;

/// Built-in WeChat Reminders service account (standalone native delivery).
pub(super) const REMINDERS_SERVICE_THREAD: &str = "gh_245d55d57927";
/// Built-in Service Notifications aggregate threads (official-client clustering).
pub(super) const SERVICE_NOTIFICATIONS_THREAD: &str = "notifymessage";
pub(super) const SERVICE_NOTIFICATIONS_ALT_THREAD: &str = "notification_messages";
pub(super) const MSG_TYPE_APP: u64 = 49;

/// Structured target chat and message carried by `#1520`'s `message["reminder"]`
/// field on a due message reminder card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReminderCardTarget {
    pub(super) thread_id: String,
    pub(super) server_id: String,
    pub(super) message_id: Option<String>,
}

fn valid_reminder_server_id(raw: &str) -> bool {
    raw.parse::<u64>()
        .ok()
        .is_some_and(|n| n > 0 && n.to_string() == raw)
}

/// Extracts the original chat and message target from `#1520`'s `message["reminder"]`
/// contract on an incoming, non-recalled due-reminder card delivered in the reminders
/// or service-notifications chat. Returns `None` for ordinary chats, favorite reminders,
/// recalled cards, older hubs without `reminder`, self-referencing targets, or malformed fields.
pub(super) fn due_reminder_target(message: &Value) -> Option<ReminderCardTarget> {
    if !is_service_notification_thread(message)
        || !message["recall"].is_null()
        || message["direction"] != "incoming"
        || message["type"].as_u64() != Some(MSG_TYPE_APP)
    {
        return None;
    }
    let reminder = message.get("reminder")?.as_object()?;
    let thread_id = reminder
        .get("threadId")
        .and_then(Value::as_str)
        .filter(|raw| {
            !raw.is_empty()
                && raw.len() <= 256
                && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
        })?
        .to_owned();
    if is_reminder_or_service_thread(&thread_id) {
        return None;
    }
    let server_id = reminder
        .get("serverId")
        .and_then(Value::as_str)
        .filter(|raw| valid_reminder_server_id(raw))?
        .to_owned();
    let message_id = reminder
        .get("messageId")
        .and_then(Value::as_str)
        .filter(|raw| !raw.is_empty() && raw.len() <= 2048 && !raw.chars().any(char::is_control))
        .map(str::to_owned);
    Some(ReminderCardTarget {
        thread_id,
        server_id,
        message_id,
    })
}

pub(super) fn is_reminder_or_service_thread(thread_id: &str) -> bool {
    matches!(
        thread_id,
        REMINDERS_SERVICE_THREAD | SERVICE_NOTIFICATIONS_THREAD | SERVICE_NOTIFICATIONS_ALT_THREAD
    )
}

pub(super) fn is_reminders_thread(message: &Value) -> bool {
    message["threadId"].as_str() == Some(REMINDERS_SERVICE_THREAD)
}

pub(super) fn is_service_notification_thread(message: &Value) -> bool {
    message["threadId"]
        .as_str()
        .is_some_and(is_reminder_or_service_thread)
}

pub(super) fn clean_notification_text(raw: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = crate::emoji::emoji_text(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn template_notification_body(summary: &Value) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(subtitle) = summary["subtitle"]
        .as_str()
        .and_then(|value| clean_notification_text(value, 180))
    {
        parts.push(subtitle);
    }
    parts.extend(template_fields(summary));
    (!parts.is_empty())
        .then(|| clean_notification_text(&parts.join(" · "), 180))
        .flatten()
}

/// Each field of a notice as `label: value`.
fn template_fields(summary: &Value) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(fields) = summary["fields"].as_array() {
        for field in fields {
            let label = field["label"]
                .as_str()
                .and_then(|raw| clean_notification_text(raw, 60));
            let value = field["value"]
                .as_str()
                .and_then(|raw| clean_notification_text(raw, 180));
            match (label, value) {
                (Some(label), Some(value)) => parts.push(format!("{label}: {value}")),
                (None, Some(value)) => parts.push(value),
                (Some(label), None) => parts.push(label),
                (None, None) => {}
            }
        }
    }
    parts
}

/// The daemon's summaries of what an Official Account posts.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum AccountSummary {
    OfficialAccountArticles {
        account_id: Option<String>,
        #[serde(default)]
        items: Vec<ArticleItem>,
    },
    TemplateNotification,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArticleItem {
    title: Option<String>,
    #[serde(default)]
    article_readable: bool,
}

/// What an Official Account posted, a Service Account included.
pub(super) enum AccountPost {
    /// Articles in the account's own chat, which are listed without an alert.
    Articles,
    /// A notice, such as a payment receipt, with its title and details if it has any.
    Notice(Option<String>),
}

/// Reads an Official Account's post, or `None` for an ordinary shared link.
///
/// Some older accounts have an ID without `gh_`, so the publisher named in the
/// message counts too. A notice can come in the same shape as articles, but has
/// no article to read.
pub(super) fn account_post(message: &Value) -> Option<AccountPost> {
    let summary = &message["summary"];
    match AccountSummary::deserialize(summary).ok()? {
        AccountSummary::TemplateNotification => Some(AccountPost::Notice(notice_text(summary))),
        AccountSummary::OfficialAccountArticles { account_id, items } => {
            let chat = message["threadId"].as_str()?;
            if !chat.starts_with("gh_") && account_id.as_deref() != Some(chat) {
                return None;
            }
            if items.iter().any(|item| item.article_readable) {
                return Some(AccountPost::Articles);
            }
            let mut titles = items.into_iter().filter_map(|item| item.title);
            Some(AccountPost::Notice(
                titles.find_map(|title| clean_notification_text(&title, 100)),
            ))
        }
    }
}

/// The title and details of a notice. Its subtitle repeats the fields as one
/// text, so it is used only without them.
fn notice_text(summary: &Value) -> Option<String> {
    let part = |key: &str, limit| {
        summary[key]
            .as_str()
            .and_then(|value| clean_notification_text(value, limit))
    };
    let mut details = template_fields(summary);
    if details.is_empty() {
        details.extend(part("subtitle", 180));
    }
    let parts: Vec<_> = part("title", 100).into_iter().chain(details).collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Structured fields from a reminder or service-notifications app card.
/// Builds on `#1493`'s `summary.kind == "template_notification"` when present,
/// falling back to parsed `message["link"]` fields (`title`, `description`,
/// `sourceName`), which remain populated on live due-reminder cards. Never
/// reads raw `message["body"]` XML and never branches on display text.
pub(super) fn service_notification_card(
    message: &Value,
) -> Option<(Option<String>, Option<String>)> {
    if !is_service_notification_thread(message)
        || !message["recall"].is_null()
        || message["direction"] != "incoming"
        || message["type"].as_u64() != Some(MSG_TYPE_APP)
    {
        return None;
    }
    let link = message["link"].as_object();
    let link_title = link
        .and_then(|obj| obj.get("title"))
        .and_then(Value::as_str)
        .and_then(|value| clean_notification_text(value, 100));
    let link_body = |title: Option<&str>| {
        link.and_then(|obj| obj.get("description"))
            .and_then(Value::as_str)
            .and_then(|value| clean_notification_text(value, 180))
            .or_else(|| {
                link.and_then(|obj| obj.get("sourceName"))
                    .and_then(Value::as_str)
                    .and_then(|value| clean_notification_text(value, 180))
                    .filter(|source| title != Some(source.as_str()))
            })
    };
    if message["summary"]["kind"] == "template_notification" {
        let summary = &message["summary"];
        let title = summary["title"]
            .as_str()
            .and_then(|value| clean_notification_text(value, 100))
            .or_else(|| {
                summary["accountName"]
                    .as_str()
                    .and_then(|value| clean_notification_text(value, 100))
            })
            .or(link_title);
        let body = template_notification_body(summary).or_else(|| link_body(title.as_deref()));
        return Some((title, body));
    }
    let _ = link?;
    let body = link_body(link_title.as_deref());
    Some((link_title, body))
}

pub(super) fn notification_reply_server_id(message: &Value) -> Option<String> {
    if is_service_notification_thread(message) {
        return None;
    }
    message["serverId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}
