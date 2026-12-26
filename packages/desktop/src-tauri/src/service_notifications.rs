//! Structured formatting helpers for incoming reminder and service-notification
//! cards (`gh_245d55d57927`, `notifymessage`, `notification_messages`).
use serde_json::Value;

/// Built-in WeChat Reminders service account (standalone native delivery).
pub(super) const REMINDERS_SERVICE_THREAD: &str = "gh_245d55d57927";
/// Built-in Service Notifications aggregate threads (official-client clustering).
pub(super) const SERVICE_NOTIFICATIONS_THREAD: &str = "notifymessage";
pub(super) const SERVICE_NOTIFICATIONS_ALT_THREAD: &str = "notification_messages";
pub(super) const MSG_TYPE_APP: u64 = 49;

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
    (!parts.is_empty())
        .then(|| clean_notification_text(&parts.join(" · "), 180))
        .flatten()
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
