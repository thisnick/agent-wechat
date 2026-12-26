use anyhow::Result;
use serde_json::{json, Value};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use wechat_api::contracts::NativeMediaGroup;

#[derive(Clone, Copy)]
pub(crate) struct Output {
    json: bool,
}

impl Output {
    pub(crate) fn new(json: bool) -> Self {
        Self { json }
    }

    pub(crate) fn is_json(self) -> bool {
        self.json
    }

    pub(crate) fn print(self, value: &impl serde::Serialize) -> Result<()> {
        let value = serde_json::to_value(value)?;
        super::outcome::record(&value);
        if self.json {
            println!("{}", serde_json::to_string_pretty(&value)?);
        } else {
            print!("{}", details(&value));
        }
        Ok(())
    }

    pub(crate) fn chats(self, value: &Value) -> Result<()> {
        if self.json {
            return self.print(value);
        }
        let Some(items) = value["items"].as_array() else {
            return self.print(value);
        };
        super::outcome::record(value);
        if items.is_empty() {
            println!("No chats found.");
        } else {
            print_table(
                ["Name", "Chat ID", "Kind", "Unread", "Last message"],
                items.iter().map(chat_row),
            );
        }
        print_cursor(value);
        if value["coverage"]["partial"] == true {
            println!("Only partial chat data is available.");
        }
        Ok(())
    }

    /// One message. A chat history's items print as a tree with their item IDs instead of as
    /// nested fields, and a Group Note's entries as a numbered list under its fields.
    pub(crate) fn message(self, value: &Value) -> Result<()> {
        if self.json {
            return self.print(value);
        }
        let formatted = format_partial_quote_for_human(value);
        let value = formatted.as_ref().unwrap_or(value);
        if let Some(text) = group_note_details(value) {
            super::outcome::record(value);
            print!("{text}");
            return Ok(());
        }
        let Some(tree) = value.get("chatHistory").and_then(chat_history_tree) else {
            return self.print(value);
        };
        super::outcome::record(value);
        // The tree replaces `body`, which renders the same history as text.
        let mut rest = value.clone();
        if let Some(fields) = rest.as_object_mut() {
            fields.remove("chatHistory");
            fields.remove("body");
        }
        print!("{}{tree}", details(&rest));
        Ok(())
    }

    pub(crate) fn messages(self, value: &Value) -> Result<()> {
        if self.json {
            return self.print(value);
        }
        let Some(items) = value["items"].as_array() else {
            return self.print(value);
        };
        super::outcome::record(value);
        if items.is_empty() {
            if value["nextCursor"].is_string() {
                println!(
                    "No matches found in this scan window; pass --cursor to scan older messages."
                );
            } else {
                println!("No messages found.");
            }
        } else {
            print_table(
                ["Sender", "Message", "Timestamp", "ID"],
                items.iter().map(message_row),
            );
        }
        print_cursor(value);
        if value["coverage"]["partial"] == true {
            println!("Only partial message history is available.");
        }
        Ok(())
    }

    pub(crate) fn tokens(self, value: &Value) -> Result<()> {
        if self.json {
            return self.print(value);
        }
        let Some(items) = value["items"].as_array() else {
            return self.print(value);
        };
        super::outcome::record(value);
        if items.is_empty() {
            println!("No access keys found.");
        } else {
            let now = wechat_store::unix_seconds();
            print_table(
                [
                    "Name",
                    "Prefix",
                    "Accounts",
                    "Scopes",
                    "Status",
                    "Last used",
                    "Expires",
                    "ID",
                ],
                items.iter().map(|item| token_row(item, now)),
            );
        }
        Ok(())
    }
}

fn format_unix_time(seconds: Option<i64>) -> String {
    seconds
        .and_then(|value| chrono::DateTime::from_timestamp(value, 0))
        .map(|dt| dt.format("%Y-%m-%d %H:%MZ").to_string())
        .unwrap_or_else(|| "—".into())
}

fn token_row(token: &Value, now: i64) -> [String; 8] {
    let name = token["name"].as_str().unwrap_or("—");
    let prefix = token["tokenPrefix"]
        .as_str()
        .map(|p| format!("{p}…"))
        .unwrap_or_else(|| "—".into());
    let accounts = token["accounts"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "—".into());
    let scopes = token["scopes"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "—".into());
    let expires_at = token["expiresAt"].as_i64();
    let status = if token["revoked"].as_bool() == Some(true) {
        "revoked"
    } else if expires_at.is_some_and(|ts| ts <= now) {
        "expired"
    } else {
        "active"
    };
    let last_used = token["lastUsedAt"]
        .as_i64()
        .map(|ts| format_unix_time(Some(ts)))
        .unwrap_or_else(|| "never".into());
    let expires = expires_at
        .map(|ts| format_unix_time(Some(ts)))
        .unwrap_or_else(|| "never".into());
    let id = token["id"].as_str().unwrap_or("—");
    [
        shortened(name, 24),
        one_line(&prefix),
        shortened(&accounts, 20),
        shortened(&scopes, 28),
        status.into(),
        last_used,
        expires,
        one_line(id),
    ]
}

fn print_table<const N: usize>(headers: [&str; N], items: impl Iterator<Item = [String; N]>) {
    let mut rows = vec![headers.map(str::to_owned)];
    rows.extend(items);
    let mut widths = [0; N];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.width());
        }
    }
    for row in rows {
        let cells: [String; N] = std::array::from_fn(|index| padded(&row[index], widths[index]));
        println!("{}", cells.join("  ").trim_end());
    }
}

fn print_cursor(value: &Value) {
    if let Some(cursor) = value["nextCursor"].as_str() {
        println!("Next cursor: {}", one_line(cursor));
    }
}

fn message_row(message: &Value) -> [String; 4] {
    let timestamp = message["createdAt"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            let timestamp = chrono::DateTime::from_timestamp(message["createTime"].as_i64()?, 0)?;
            Some(timestamp.to_rfc3339())
        });
    let kind = message["type"]
        .as_i64()
        .or_else(|| message["messageType"].as_i64());
    let sender = if message["direction"] == "outgoing" || message["outgoing"] == true {
        "You"
    } else {
        message["senderId"]
            .as_str()
            .or_else(|| message["sender"].as_str())
            .unwrap_or(if matches!(kind, Some(10000 | 10002)) {
                "System"
            } else {
                "Unknown sender"
            })
    };
    let label = match kind {
        Some(3) => "[Photo]",
        Some(34) => &transcript_label(message),
        Some(43 | 62) => "[Video]",
        Some(47) => "[Sticker]",
        Some(wechat_core::app_subtypes::MESSAGE_TYPE) => app_message_label(message),
        _ => "[Message text unavailable]",
    };
    let body = message["recall"]["replacementText"]
        .as_str()
        .or_else(|| message["body"].as_str())
        .or_else(|| message["content"]["text"].as_str())
        .filter(|text| !text.trim().is_empty())
        .map_or_else(|| media_group_label(message, label), str::to_owned);
    let body = match upload_size(message) {
        Some(size) => format!("{body} ({})", format_size(size)),
        None => body,
    };
    let badge = security_badge(message);
    let text_width = badge.map_or(MESSAGE_WIDTH, |label| {
        MESSAGE_WIDTH.saturating_sub(label.width() + 1)
    });
    let body = match message["translation"]["text"].as_str() {
        Some(text) if !text.is_empty() => translated_cell(&body, text, text_width),
        _ => body,
    };
    let body = match badge {
        Some(label) => format!("{label} {body}"),
        None => body,
    };
    let id = message["id"]
        .as_str()
        .or_else(|| message["observationId"].as_str())
        .unwrap_or("—");
    // Encoded IDs start with shared metadata. Keep the suffix, which contains
    // the local message number, so nearby rows are easier to distinguish.
    let id = if id.len() > 12 && id.is_ascii() {
        format!("…{}", one_line(&id[id.len() - 11..]))
    } else {
        shortened(id, 12)
    };
    [
        shortened(sender, 18),
        shortened(&words(&body), MESSAGE_WIDTH),
        one_line(timestamp.as_deref().unwrap_or("—")),
        id,
    ]
}

/// Columns of a message row's text.
const MESSAGE_WIDTH: usize = 42;

/// `text` on one line, with single spaces.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A message's text and its translation. Each gets half the column, and what
/// the other leaves free. Who translated it is left to `--json`.
fn translated_cell(body: &str, translation: &str, max_width: usize) -> String {
    const ARROW: &str = " → ";
    let (body, translation) = (words(body), words(translation));
    let width = max_width.saturating_sub(ARROW.width());
    let for_body = (width - width / 2).max(width.saturating_sub(translation.width()));
    let body = shortened(&body, for_body);
    let rest = shortened(&translation, width.saturating_sub(body.width()));
    format!("{body}{ARROW}{rest}")
}

/// The name of the service that made a transcript or translation, for people to read.
pub(crate) fn provider_name(provider: &Value) -> String {
    match provider.as_str() {
        Some("wechat") => "WeChat".into(),
        Some(other) => one_line(other),
        None => "Unknown provider".into(),
    }
}

/// A voice note's label, with its transcript when it has one. The column is
/// narrow, so who made the transcript is left to `wx messages transcribe` and
/// `--json`.
fn transcript_label(message: &Value) -> String {
    let transcript = &message["transcript"];
    match transcript["text"].as_str().filter(|text| !text.is_empty()) {
        Some(text) => format!("[Voice] {text}"),
        None => "[Voice message]".into(),
    }
}

/// `label` with the size of the group of photos and videos the message was
/// sent in, such as `[Photo, group of 3]`. Only photos, videos and recalled
/// members carry a group, and a recalled one always has a body.
fn media_group_label(message: &Value, label: &str) -> String {
    let Ok(group) = serde_json::from_value::<NativeMediaGroup>(message["mediaGroup"].clone())
    else {
        return label.to_owned();
    };
    let name = label.trim_start_matches('[').trim_end_matches(']');
    match group.count {
        0 => format!("[{name}, group]"),
        count => format!("[{name}, group of {count}]"),
    }
}

/// The size of the file an upload notice announces, from its summary.
fn upload_size(message: &Value) -> Option<u64> {
    match serde_json::from_value(message["summary"].clone()).ok()? {
        wechat_core::MessageSummary::FileUpload { size, .. } => size,
        _ => None,
    }
}

/// Short label for an active WeChat safety check on a message row. Omitted when
/// there is no check or every reported value is zero / absent.
fn security_badge(message: &Value) -> Option<&'static str> {
    let check: wechat_core::MessageSecurityCheck =
        serde_json::from_value(message.get("security")?.clone()).ok()?;
    let risk = check.risk_file_flag.is_some_and(|v| v != 0)
        || check
            .risk_warning_url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty());
    let folded = check.fold_reduce.is_some_and(|v| v != 0);
    let restricted = check.block_range.is_some_and(|v| v != 0);
    match (risk, folded, restricted) {
        (true, true, _) => Some("[Risk, folded]"),
        (true, false, _) => Some("[Risk]"),
        (false, true, _) => Some("[Folded]"),
        (false, false, true) => Some("[Restricted]"),
        (false, false, false) => None,
    }
}

/// What a type-49 row with no text shows, by its subtype, in the words the daemon's own
/// bodies use. The subtype comes from the API's `appMessageType`, or from a raw profile row's
/// `localType`.
fn app_message_label(message: &Value) -> &'static str {
    use wechat_core::app_subtypes;
    let subtype = message["appMessageType"].as_u64().or_else(|| {
        let local_type = message["localType"].as_str()?.parse::<u64>().ok()?;
        Some(local_type >> 32)
    });
    match subtype.and_then(|value| i32::try_from(value).ok()) {
        Some(app_subtypes::FILE) => "[File]",
        Some(app_subtypes::STICKER) => "[Sticker]",
        Some(app_subtypes::CHAT_HISTORY) => "[Chat History]",
        Some(app_subtypes::MINI_PROGRAM | app_subtypes::MINI_PROGRAM_ALTERNATE) => "[Mini Program]",
        Some(app_subtypes::CHANNELS_VIDEO) => "[Channels]",
        _ => "[Shared content]",
    }
}

/// A chat history as indented lines: `[id] sender: summary`, nested items one level deeper. None
/// when the value is not a chat history this build can read, such as one with a newer item kind.
pub(crate) fn chat_history_tree(history: &Value) -> Option<String> {
    let history: wechat_core::ChatHistory = serde_json::from_value(history.clone()).ok()?;
    let mut out = String::from("Chat history:");
    if let Some(title) = &history.title {
        out.push(' ');
        out.push_str(&one_line(title));
    }
    out.push('\n');
    chat_history_items(&mut out, &history.items, 1);
    if history.truncated {
        out.push_str("  Some items were left out because the history is too large.\n");
    }
    Some(out)
}

/// A Group Note's fields, then its entries as a numbered list. `body` always stays: it holds the
/// note's whole text, and the parsed entries can leave out a part the parser couldn't read.
fn group_note_details(value: &Value) -> Option<String> {
    let list = value.get("summary").and_then(group_note_entries)?;
    let mut rest = value.clone();
    if let Some(summary) = rest["summary"].as_object_mut() {
        summary.remove("entries");
    }
    Some(format!("{}{list}", details(&rest)))
}

/// A Group Note's entries as numbered lines with who added each and when. None for any other
/// summary.
pub(crate) fn group_note_entries(summary: &Value) -> Option<String> {
    let wechat_core::MessageSummary::GroupNote { entries, .. } =
        serde_json::from_value(summary.clone()).ok()?
    else {
        return None;
    };
    let mut out = String::from("Entries:");
    if entries.is_empty() {
        out.push_str(" (none)");
    }
    out.push('\n');
    for (index, entry) in entries.iter().enumerate() {
        let added: Vec<String> = [entry.sender_id.as_deref(), entry.created_at.as_deref()]
            .into_iter()
            .flatten()
            .map(one_line)
            .collect();
        out.push_str(&format!("  {}. {}", index + 1, one_line(&entry.text)));
        if !added.is_empty() {
            out.push_str(&format!(" ({})", added.join(", ")));
        }
        out.push('\n');
    }
    Some(out)
}

fn chat_history_items(out: &mut String, items: &[wechat_core::ChatHistoryItem], depth: usize) {
    use wechat_core::ChatHistoryUnavailable;
    for item in items {
        let indent = "  ".repeat(depth);
        let sender = item
            .sender_name
            .as_deref()
            .map(|name| format!("{}: ", one_line(name)))
            .unwrap_or_default();
        out.push_str(&format!(
            "{indent}[{}] {sender}{}\n",
            one_line(&item.id),
            chat_history_summary(item)
        ));
        match (item.unavailable, &item.items) {
            (Some(ChatHistoryUnavailable::DepthLimit), _) => {
                out.push_str(&format!("{indent}  (nested too deeply to show)\n"));
            }
            (Some(ChatHistoryUnavailable::Unreadable), _) => {
                out.push_str(&format!("{indent}  (nested history unavailable)\n"));
            }
            (None, Some(children)) => chat_history_items(out, children, depth + 1),
            (None, None) => {}
        }
    }
}

fn chat_history_summary(item: &wechat_core::ChatHistoryItem) -> String {
    let label = item.kind.label();
    let mut parts: Vec<String> = label.iter().map(|label| (*label).to_owned()).collect();
    if let Some(value) = item.title.as_deref().or(item.text.as_deref()) {
        // Senders often write a placeholder such as `[Sticker]` as the text; the label says it.
        let placeholder = value.starts_with('[') && value.ends_with(']');
        if label.is_none() || !placeholder {
            parts.push(one_line(value));
        }
    }
    if let Some(bytes) = item.advertised_byte_length {
        parts.push(format_size(bytes));
    }
    if let Some(seconds) = item.duration_seconds {
        parts.push(format!("{seconds} s"));
    }
    if let Some(url) = &item.url {
        parts.push(one_line(url));
    }
    if parts.is_empty() {
        "[Item]".into()
    } else {
        parts.join(" ")
    }
}

fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    // Compare after rounding to one decimal, so 1048575 bytes reads 1.0 MiB, not 1024.0 KiB.
    while value >= 1023.95 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// The unread count, with a note when the chat was marked unread by hand.
fn unread_cell(chat: &Value) -> String {
    let count = chat["unreadCount"]
        .as_i64()
        .map_or_else(|| "—".into(), |count| count.to_string());
    if chat["markedUnread"] == true {
        format!("{count} (marked)")
    } else {
        count
    }
}

fn chat_row(chat: &Value) -> [String; 5] {
    let id = chat["id"].as_str().or_else(|| chat["username"].as_str());
    let name = chat["displayName"]
        .as_str()
        .or_else(|| chat["label"].as_str())
        .filter(|name| !name.is_empty())
        .or(id);
    let kind = chat["kind"].as_str().or_else(|| {
        chat["username"].as_str().map(|username| {
            if username.ends_with("@chatroom") {
                "group"
            } else {
                "direct"
            }
        })
    });
    [
        shortened(name.unwrap_or("—"), 28),
        one_line(id.unwrap_or("—")),
        one_line(kind.unwrap_or("—")),
        unread_cell(chat),
        shortened(chat["lastMessage"]["text"].as_str().unwrap_or("—"), 40),
    ]
}

fn shortened(text: &str, limit: usize) -> String {
    let text = one_line(text);
    if text.width() <= limit {
        return text;
    }
    let mut width = 0;
    let mut preview = String::new();
    for c in text.chars() {
        width += c.width().unwrap_or(0);
        if width >= limit {
            break;
        }
        preview.push(c);
    }
    preview.push('…');
    preview
}

/// Replace `quote.partial` with a compact human-readable `excerpt` field carrying `…`
/// truncation markers while leaving JSON output untouched.
fn format_partial_quote_for_human(value: &Value) -> Option<Value> {
    let partial = value.get("quote")?.get("partial")?;
    let text = partial.get("text")?.as_str()?;
    let before = partial
        .get("truncatedBefore")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let after = partial
        .get("truncatedAfter")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let excerpt = format!(
        "{}{}{}",
        if before { "…" } else { "" },
        text,
        if after { "…" } else { "" }
    );
    let mut cloned = value.clone();
    if let Some(quote) = cloned.get_mut("quote").and_then(Value::as_object_mut) {
        quote.remove("partial");
        quote.insert("excerpt".into(), Value::String(excerpt));
    }
    Some(cloned)
}

fn padded(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width - text.width()))
}

pub(crate) fn details(value: &Value) -> String {
    let mut result = String::new();
    render(&mut result, value, 0, "", true);
    result
}

fn render(result: &mut String, value: &Value, depth: usize, prefix: &str, labels: bool) {
    let has_children = match value {
        Value::Object(fields) => !fields.is_empty(),
        Value::Array(items) => !items.is_empty(),
        _ => false,
    };
    let has_prefix = !prefix.is_empty();
    if has_prefix || !has_children {
        result.push_str(&"  ".repeat(depth));
    }
    if has_children && has_prefix {
        result.push_str(prefix.trim_end());
        result.push('\n');
    } else {
        result.push_str(prefix);
    }
    let child_depth = depth + usize::from(has_prefix);
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (key, value) in fields {
                let field = if labels { label(key) } else { one_line(key) };
                // Saved servers and profiles are maps keyed by the user's name.
                let child_labels = key != "items" || !value.is_object();
                // A favorite's star that isn't known is not "no star".
                let unknown = labels && key == "starred" && value.is_null();
                let value = if unknown { &json!("unknown") } else { value };
                render(
                    result,
                    value,
                    child_depth,
                    &format!("{field}: "),
                    child_labels,
                );
            }
        }
        Value::Array(items) if !items.is_empty() => {
            for item in items {
                render(result, item, child_depth, "- ", true);
            }
        }
        Value::Object(_) | Value::Array(_) => result.push_str("(none)\n"),
        value => {
            result.push_str(&scalar(value));
            result.push('\n');
        }
    }
}

fn scalar(value: &Value) -> String {
    match value {
        Value::Null => "—".into(),
        Value::Bool(true) => "Yes".into(),
        Value::Bool(false) => "No".into(),
        Value::String(text) => one_line(text),
        value => value.to_string(),
    }
}

fn one_line(text: &str) -> String {
    let mut safe = String::new();
    for c in text.chars() {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            safe.extend(c.escape_debug());
        } else {
            safe.push(c);
        }
    }
    safe
}

fn label(key: &str) -> String {
    let mut chars = key.chars();
    let mut label = String::new();
    let Some(first) = chars.next() else {
        return label;
    };
    label.extend(first.to_uppercase());
    let mut previous = first;
    for c in chars {
        if c.is_ascii_uppercase() && (previous.is_ascii_lowercase() || previous.is_ascii_digit()) {
            label.push(' ');
        }
        label.push(c);
        previous = c;
    }
    let words = label.split(' ').map(|word| match word {
        "Id" => "ID",
        "Url" => "URL",
        word => word,
    });
    one_line(&words.collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chat_list_notes_a_chat_marked_unread_by_hand() {
        use serde_json::json;
        let unread = |chat: Value| chat_row(&chat)[3].clone();
        assert_eq!(
            unread(json!({"unreadCount": 0, "markedUnread": true})),
            "0 (marked)"
        );
        assert_eq!(
            unread(json!({"unreadCount": 2, "markedUnread": false})),
            "2"
        );
        assert_eq!(unread(json!({"unreadCount": null})), "—");
    }

    #[test]
    fn app_messages_without_text_print_their_subtype() {
        let body = |message: Value| message_row(&message)[1].clone();
        for (subtype, label) in [
            (6, "[File]"),
            (8, "[Sticker]"),
            (19, "[Chat History]"),
            (33, "[Mini Program]"),
            (36, "[Mini Program]"),
            (51, "[Channels]"),
            (5, "[Shared content]"),
        ] {
            let api = serde_json::json!({"type":49,"appMessageType":subtype,"body":null});
            assert_eq!(body(api), label, "API subtype {subtype}");
            let raw = serde_json::json!({"messageType":49,"localType":((subtype as u64) << 32 | 49).to_string()});
            assert_eq!(body(raw), label, "raw subtype {subtype}");
        }
        // Text still wins over the label, and a row with no subtype keeps the generic one.
        let text = serde_json::json!({"type":49,"appMessageType":6,"body":"[File] q3.pdf"});
        assert_eq!(body(text), "[File] q3.pdf");
        assert_eq!(body(serde_json::json!({"type":49})), "[Shared content]");
    }

    #[test]
    fn grouped_photos_and_videos_print_their_group_size() {
        let body = |message: Value| message_row(&message)[1].clone();
        let group = serde_json::json!({"id":"g","count":3,"type":1});
        assert_eq!(
            body(serde_json::json!({"type":3,"body":null,"mediaGroup":group})),
            "[Photo, group of 3]"
        );
        assert_eq!(
            body(
                serde_json::json!({"type":43,"body":null,"mediaGroup":{"id":"g","count":0,"type":0}})
            ),
            "[Video, group]"
        );
        assert_eq!(body(serde_json::json!({"type":3,"body":null})), "[Photo]");
        let recalled =
            serde_json::json!({"type":10000,"body":"[Message recalled]","mediaGroup":group});
        assert_eq!(body(recalled), "[Message recalled]");
    }

    #[test]
    fn a_transcript_prints_after_a_short_label() {
        let body = |transcript: Value| {
            message_row(&serde_json::json!({"type":34,"body":null,"transcript":transcript}))[1]
                .clone()
        };
        assert_eq!(body(Value::Null), "[Voice message]");
        let said = "See you at the station at eight";
        let done = serde_json::json!({"provider":"wechat","status":"done","text":said});
        assert_eq!(body(done), format!("[Voice] {said}"));
        let failed = serde_json::json!({"provider":"wechat","status":"failed","text":""});
        assert_eq!(body(failed), "[Voice message]");
    }

    #[test]
    fn a_translation_prints_after_the_text_and_both_stay_visible() {
        let cell = |body: &str, text: &str| {
            message_row(&serde_json::json!({"type":1,"body":body,
                "translation":{"provider":"wechat","text":text,"to":"zh_CN"}}))[1]
                .clone()
        };
        assert_eq!(cell("Hi", "你好"), "Hi → 你好");
        let long = "Could you send me the minutes of yesterday's meeting?";
        assert_eq!(
            cell(long, "能把昨天的会议记录发给我吗？"),
            "Could you send me t… → 能把昨天的会议记录…"
        );
        assert_eq!(
            cell(long, "会议"),
            "Could you send me the minutes of y… → 会议"
        );
        assert_eq!(
            cell("会议", long),
            "会议 → Could you send me the minutes of y…"
        );
    }

    #[test]
    fn an_upload_notice_prints_its_size_until_the_file_replaces_it() {
        let notice = serde_json::json!({"type":49,"appMessageType":74,"body":"[File uploading] q3.pdf",
            "summary":{"kind":"file_upload","filename":"q3.pdf","size":31_457_280}});
        assert_eq!(
            message_row(&notice)[1],
            "[File uploading] q3.pdf (30.0 MiB)"
        );
        let unsized_notice = serde_json::json!({"type":49,"appMessageType":74,"body":"[File uploading] q3.pdf",
            "summary":{"kind":"file_upload","filename":"q3.pdf"}});
        assert_eq!(message_row(&unsized_notice)[1], "[File uploading] q3.pdf");
        let file = serde_json::json!({"type":49,"appMessageType":6,"body":null});
        assert_eq!(message_row(&file)[1], "[File]");
    }

    #[test]
    fn group_note_details_keep_the_body_when_an_entry_is_missing() {
        // The parser skipped the second entry, so only the body still has it.
        let value = serde_json::json!({"id":"m1","body":"Lunch\n\n1. Daniel ramen\n2. Alex dumplings",
            "summary":{"kind":"group_note","noteId":"1_2","title":"Lunch","entries":[{"text":"Daniel ramen"}]}});
        let text = group_note_details(&value).unwrap();
        assert!(text.contains("Alex dumplings"), "{text}");
        assert!(text.ends_with("Entries:\n  1. Daniel ramen\n"), "{text}");
        assert!(group_note_details(&serde_json::json!({"body":"hi"})).is_none());
    }

    #[test]
    fn group_note_entries_print_as_a_numbered_list() {
        let summary = serde_json::json!({"kind":"group_note","noteId":"1_2","title":"Lunch",
            "entries":[{"senderId":"wxid_a","text":"Daniel ramen","createdAt":"2026-12-05T17:24:27+00:00"},
                {"text":"Alex\ndumplings"}]});
        assert_eq!(
            group_note_entries(&summary).unwrap(),
            "Entries:\n  1. Daniel ramen (wxid_a, 2026-12-05T17:24:27+00:00)\n  2. Alex\\ndumplings\n"
        );
        let preview = serde_json::json!({"kind":"group_note","noteId":"1_2","entries":[]});
        assert_eq!(group_note_entries(&preview).unwrap(), "Entries: (none)\n");
        assert!(group_note_entries(&serde_json::json!({"kind":"note"})).is_none());
    }

    #[test]
    fn chat_history_prints_as_a_tree_with_item_ids() {
        let history = serde_json::json!({"title":"Team chat","truncated":true,"items":[
            {"id":"0","kind":"text","senderName":"Alice","text":"see\nthese"},
            {"id":"1","kind":"image","senderName":"Alice","advertisedByteLength":2048},
            {"id":"2","kind":"file","title":"q3.pdf","advertisedByteLength":31_457_280},
            {"id":"3","kind":"chat_history","senderName":"Bob","title":"Inner","items":[
                {"id":"3_0","kind":"video","senderName":"Carol","durationSeconds":12}]},
            {"id":"4","kind":"chat_history","unavailable":"depth_limit"},
            {"id":"5","kind":"file","advertisedByteLength":1_048_575},
            {"id":"6","kind":"sticker","text":"[Sticker]"},
            {"id":"7","kind":"contact_card"}]});
        assert_eq!(
            chat_history_tree(&history).unwrap(),
            "Chat history: Team chat\n  [0] Alice: see\\nthese\n  [1] Alice: [Image] 2.0 KiB\n  [2] [File] q3.pdf 30.0 MiB\n  [3] Bob: [Chat History] Inner\n    [3_0] Carol: [Video] 12 s\n  [4] [Chat History]\n    (nested too deeply to show)\n  [5] [File] 1.0 MiB\n  [6] [Sticker]\n  [7] [Contact Card]\n  Some items were left out because the history is too large.\n"
        );
        // A kind this build does not know falls back to the generic printout.
        let newer = serde_json::json!({"truncated":false,"items":[{"id":"0","kind":"hologram"}]});
        assert!(chat_history_tree(&newer).is_none());
    }

    #[test]
    fn a_star_that_is_not_known_prints_as_unknown() {
        let list = json!({"items": [
            {"id": 1, "starred": null, "title": null},
            {"id": 2, "starred": false},
            {"id": 3, "starred": true},
        ]});
        let text = details(&list);
        assert_eq!(text.matches("Starred: unknown\n").count(), 1);
        assert_eq!(text.matches("Starred: No\n").count(), 1);
        assert_eq!(text.matches("Starred: Yes\n").count(), 1);
        assert!(text.contains("Title: —\n"));
    }

    #[test]
    fn partial_quote_details_format_excerpt_with_ellipsis_markers() {
        let mid = serde_json::json!({
            "id": "m2",
            "body": "Works for me",
            "quote": {
                "serverId": "101",
                "partial": {
                    "text": "Tuesday at 5pm",
                    "truncatedBefore": true,
                    "truncatedAfter": true
                }
            }
        });
        let formatted = format_partial_quote_for_human(&mid).unwrap();
        let text = details(&formatted);
        assert!(text.contains("Excerpt: …Tuesday at 5pm…\n"), "{text}");
        assert!(!text.contains("Partial:"), "{text}");

        let prefix = serde_json::json!({
            "quote": {
                "partial": {
                    "text": "Hello",
                    "truncatedBefore": false,
                    "truncatedAfter": true
                }
            }
        });
        let prefix_text = details(&format_partial_quote_for_human(&prefix).unwrap());
        assert!(prefix_text.contains("Excerpt: Hello…\n"), "{prefix_text}");

        let whole = serde_json::json!({"id": "m1", "quote": {"serverId": "101"}});
        assert!(format_partial_quote_for_human(&whole).is_none());
    }

    #[test]
    fn mini_program_single_message_details_print_link_fields_while_list_rows_omit_them() {
        let message = serde_json::json!({
            "id": "msg_mp_demo",
            "type": 49,
            "appMessageType": 33,
            "body": "[Mini Program]\nExpress Demo\nParcel delivery status",
            "summary": {
                "kind": "mini_program",
                "appName": "Express Demo",
                "title": "Parcel delivery status",
                "isProfileCard": false
            },
            "miniProgram": {
                "appId": "wx0123456789abcdef",
                "appUsername": "gh_0123456789ab@app",
                "pagePath": "pages/detail/index.html?waybillCode=DEMO%2F123&from=share",
                "hasShareToken": true
            }
        });
        let text = details(&message);
        assert!(text.contains("Mini Program:\n"), "{text}");
        assert!(text.contains("  App ID: wx0123456789abcdef\n"), "{text}");
        assert!(
            text.contains("  App Username: gh_0123456789ab@app\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "  Page Path: pages/detail/index.html?waybillCode=DEMO%2F123&from=share\n"
            ),
            "{text}"
        );
        assert!(text.contains("  Has Share Token: Yes\n"), "{text}");

        // List rows never display miniProgram link fields even if present on an object.
        let row = message_row(&message).join(" ");
        assert!(row.contains("[Mini Program]"), "{row}");
        assert!(!row.contains("wx0123456789abcdef"), "{row}");
        assert!(!row.contains("gh_0123456789ab@app"), "{row}");
        assert!(!row.contains("DEMO%2F123"), "{row}");
        assert!(!row.contains("Share Token"), "{row}");

        // Missing appId and pagePath with hasShareToken: false prints cleanly.
        let minimal = serde_json::json!({
            "id": "msg_mp_min",
            "type": 49,
            "appMessageType": 33,
            "body": "[Mini Program]\nExpress Demo",
            "summary": {
                "kind": "mini_program",
                "appName": "Express Demo",
                "isProfileCard": true
            },
            "miniProgram": {
                "appUsername": "gh_only@app",
                "hasShareToken": false
            }
        });
        let min_text = details(&minimal);
        assert!(min_text.contains("Mini Program:\n"), "{min_text}");
        assert!(!min_text.contains("App ID:"), "{min_text}");
        assert!(!min_text.contains("Page Path:"), "{min_text}");
        assert!(
            min_text.contains("  App Username: gh_only@app\n"),
            "{min_text}"
        );
        assert!(min_text.contains("  Has Share Token: No\n"), "{min_text}");
    }

    #[test]
    fn security_check_prints_details_and_marks_active_flags_in_list_rows() {
        let folded = serde_json::json!({
            "id": "msg_folded",
            "type": 49,
            "appMessageType": 5,
            "body": "[Link] Shared clip",
            "security": {
                "foldReduce": 1,
                "blockRange": 0,
                "riskFileFlag": 0
            }
        });
        let text = details(&folded);
        assert!(text.contains("Security:\n"), "{text}");
        assert!(text.contains("  Fold Reduce: 1\n"), "{text}");
        assert!(text.contains("  Block Range: 0\n"), "{text}");
        assert!(text.contains("  Risk File Flag: 0\n"), "{text}");
        assert_eq!(message_row(&folded)[1], "[Folded] [Link] Shared clip");

        let cleared = serde_json::json!({
            "id": "msg_cleared",
            "type": 49,
            "appMessageType": 5,
            "body": "[Link] Shared clip",
            "security": {
                "foldReduce": 0,
                "blockRange": 0,
                "riskFileFlag": 0
            }
        });
        assert_eq!(message_row(&cleared)[1], "[Link] Shared clip");

        let risk = serde_json::json!({
            "id": "msg_risk",
            "type": 49,
            "appMessageType": 6,
            "body": "[File] report.pdf",
            "security": {
                "riskFileFlag": 4,
                "riskWarningUrl": "https://example.invalid/warning"
            }
        });
        let risk_text = details(&risk);
        assert!(
            risk_text.contains("  Risk Warning URL: https://example.invalid/warning\n"),
            "{risk_text}"
        );
        assert_eq!(message_row(&risk)[1], "[Risk] [File] report.pdf");

        let blank_url = serde_json::json!({
            "id": "msg_blank",
            "type": 1,
            "body": "Hello",
            "security": { "riskWarningUrl": "   " }
        });
        assert_eq!(message_row(&blank_url)[1], "Hello");

        let translated_folded = serde_json::json!({
            "id": "msg_tf",
            "type": 1,
            "body": "Shared link with a long title to wrap cleanly",
            "translation": { "provider": "wechat", "text": "共享链接的长标题文本", "to": "zh_CN" },
            "security": { "foldReduce": 1 }
        });
        let cell = &message_row(&translated_folded)[1];
        assert!(cell.starts_with("[Folded] "), "{cell}");
        assert!(cell.contains(" → 共享"), "{cell}");
        assert!(cell.width() <= MESSAGE_WIDTH, "{cell}");
    }
}
