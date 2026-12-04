//! Display text for Combine and Forward chat histories (appmsg 19, and subtype-40 stubs).
//! The items come from `chat_history`, which reads each XML layer once.
use crate::chat_history::{
    self, utf8_prefix, ChatHistory, ChatHistoryItem, ChatHistoryItemKind, ChatHistoryUnavailable,
    Forwarded,
};
#[cfg(test)]
use crate::chat_history::{MAX_DEPTH, MAX_ITEMS, MAX_XML_NODES};

const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const TRUNCATED: &str = "\n[Chat History truncated]";
const UNAVAILABLE: &str = "[Chat History unavailable]";

/// Keep the legacy title-only fallback, but never return unbounded XML.
pub(super) fn fallback_title(title: &str) -> String {
    if title.is_empty() {
        return UNAVAILABLE.into();
    }
    if title.len() <= MAX_OUTPUT_BYTES {
        return title.to_owned();
    }
    format!(
        "{}{TRUNCATED}",
        utf8_prefix(title, MAX_OUTPUT_BYTES - TRUNCATED.len())
    )
}

#[derive(Default)]
struct Lines {
    output: String,
    truncated: bool,
}

impl Lines {
    fn line(&mut self, depth: usize, value: &str) {
        if self.truncated {
            return;
        }
        let line = format!(
            "{}{}{value}",
            if self.output.is_empty() { "" } else { "\n" },
            "  ".repeat(depth)
        );
        let available = (MAX_OUTPUT_BYTES - TRUNCATED.len()).saturating_sub(self.output.len());
        if line.len() > available {
            self.output.push_str(utf8_prefix(&line, available));
            self.truncate();
        } else {
            self.output.push_str(&line);
        }
    }

    fn truncate(&mut self) {
        if !self.truncated {
            self.output.push_str(TRUNCATED);
            self.truncated = true;
        }
    }

    fn items(&mut self, items: &[ChatHistoryItem], depth: usize) {
        for item in items {
            let body = item_body(item);
            self.line(
                depth,
                &match &item.sender_name {
                    Some(sender) => format!("{sender}: {body}"),
                    None => body,
                },
            );
            if self.truncated {
                return;
            }
            match (&item.items, item.unavailable) {
                (Some(children), _) => self.items(children, depth + 1),
                (None, Some(ChatHistoryUnavailable::DepthLimit)) => {
                    self.line(depth + 1, "[Nested chat history omitted: depth limit]");
                }
                (None, Some(ChatHistoryUnavailable::Unreadable)) => {
                    self.line(depth + 1, "[Nested chat history unavailable]");
                }
                (None, None) => {}
            }
        }
    }
}

/// One line of text for an item: its title or text, or a label for its kind.
fn item_body(item: &ChatHistoryItem) -> String {
    let label = match item.kind {
        ChatHistoryItemKind::ChatHistory => {
            return match item.title.as_ref().or(item.text.as_ref()) {
                Some(title) => format!("[Chat History] {title}"),
                None => "[Chat History]".into(),
            };
        }
        ChatHistoryItemKind::Image => "[Image]",
        ChatHistoryItemKind::Voice => "[Voice]",
        ChatHistoryItemKind::Video => "[Video]",
        ChatHistoryItemKind::Link => "[Link]",
        ChatHistoryItemKind::Location => "[Location]",
        ChatHistoryItemKind::Music => "[Music]",
        ChatHistoryItemKind::File => "[File]",
        ChatHistoryItemKind::ContactCard => "[Contact Card]",
        ChatHistoryItemKind::MiniProgram => "[Mini Program]",
        ChatHistoryItemKind::Note => "[Note]",
        ChatHistoryItemKind::Channels => "[Channels]",
        ChatHistoryItemKind::ChannelsLive => "[Channels Live]",
        ChatHistoryItemKind::Sticker => "[Sticker]",
        ChatHistoryItemKind::Text | ChatHistoryItemKind::Other => "[media]",
    };
    match (item.kind, &item.title, &item.text) {
        // A file's title is its name; without the label an agent cannot tell it is a file.
        (ChatHistoryItemKind::File, Some(name), _) => format!("{label} {name}"),
        (_, Some(value), _) | (_, None, Some(value)) => value.clone(),
        (_, None, None) => label.into(),
    }
}

fn render_history(title: &str, history: &ChatHistory) -> String {
    let mut lines = Lines::default();
    lines.line(
        0,
        &if title.is_empty() {
            "[Chat History]".into()
        } else {
            format!("[Chat History] {title}")
        },
    );
    lines.items(&history.items, 0);
    if history.truncated {
        lines.truncate();
    }
    lines.output
}

/// The `body` text of a chat history or stub: its items when they could be read, otherwise
/// its title (subtype 19) or an explicit unavailable marker (subtype 40). Never raw XML.
pub(crate) fn body(forwarded: &Forwarded) -> String {
    match &forwarded.history {
        Some(history) => render_history(&forwarded.title, history),
        None if forwarded.subtype == 19 => fallback_title(&forwarded.title),
        None => unavailable_stub_body(&forwarded.title, forwarded.description.as_deref()),
    }
}

/// None means this is not a well-formed outer subtype-19 message. Other appmsg
/// types retain their existing formatting. Missing/invalid records use a title
/// fallback, not raw XML; missing nested records are labeled explicitly.
pub(super) fn render(content: &str) -> Option<String> {
    chat_history::read(content)
        .filter(|forwarded| forwarded.subtype == 19)
        .map(|forwarded| body(&forwarded))
}

fn unavailable_stub_body(title: &str, description: Option<&str>) -> String {
    let title = title.trim();
    let description = description
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != title);
    if title.is_empty() && description.is_none() {
        return UNAVAILABLE.into();
    }
    let mut prefix = if title.is_empty() {
        "[Chat History]".to_owned()
    } else {
        format!("[Chat History] {title}")
    };
    if let Some(des) = description {
        prefix.push('\n');
        prefix.push_str(des);
    }
    let trailer = format!("\n{UNAVAILABLE}");
    let budget = MAX_OUTPUT_BYTES.saturating_sub(trailer.len());
    if prefix.len() > budget {
        prefix = utf8_prefix(&prefix, budget).to_owned();
    }
    format!("{prefix}{trailer}")
}

#[cfg(test)]
#[path = "forwarded_tests.rs"]
mod tests;
