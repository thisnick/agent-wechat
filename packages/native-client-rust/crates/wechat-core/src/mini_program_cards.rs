//! Read-only Mini Program card (`49/33` and `49/36`) summary and `<weappinfo>` parsing.
//!
//! Display-safe fields (`title`, `description`, `appName`, `isProfileCard`) are returned on
//! every normalized read. Page link metadata (`appId`, `appUsername`, `pagePath`,
//! `hasShareToken`) is populated only on single-message reads
//! (`GET /v1/accounts/{account}/messages/{id}` and `wx messages get`). Raw share token values
//! (`<shareId>`, `<sharekey>`, etc.) are never returned, logged, or persisted outside the
//! canonical profile row.
use crate::app_subtypes;
use crate::message_summary::strip_group_sender_prefix;
use crate::quotes::{child, leaf};
use crate::readonly_summaries::{bounded_display_text, child_display, parse_xml_bounded};
use crate::MessageSummary;
use serde_json::{json, Map, Value};

const MAX_XML_BYTES: usize = 256 * 1024;
const MAX_APP_ID_BYTES: usize = 128;
const MAX_APP_USERNAME_BYTES: usize = 256;
const MAX_PAGE_PATH_BYTES: usize = 8192;

/// Raw trimmed `<weappinfo>` tags extracted by one shared parser for both
/// `forwards.rs` echo matching and single-message Mini Program enrichment.
pub(crate) struct RawWeappTags {
    pub(crate) app_id: Option<String>,
    pub(crate) app_username: Option<String>,
    pub(crate) page_path: Option<String>,
    pub(crate) has_share_token: bool,
    pub(crate) weapp_type: Option<i32>,
}

struct WeappLinkDetails {
    app_id: Option<String>,
    app_username: Option<String>,
    page_path: Option<String>,
    has_share_token: bool,
}

impl WeappLinkDetails {
    fn from_tags(tags: &RawWeappTags) -> Self {
        Self {
            app_id: tags
                .app_id
                .as_deref()
                .and_then(|value| bounded_identifier(value, MAX_APP_ID_BYTES)),
            app_username: tags
                .app_username
                .as_deref()
                .and_then(|value| bounded_identifier(value, MAX_APP_USERNAME_BYTES)),
            page_path: tags.page_path.as_deref().and_then(bounded_page_path),
            has_share_token: tags.has_share_token,
        }
    }

    fn is_empty(&self) -> bool {
        self.app_id.is_none()
            && self.app_username.is_none()
            && self.page_path.is_none()
            && !self.has_share_token
    }
}

fn trimmed_leaf(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    let raw = child(node, name).and_then(leaf)?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn bounded_identifier(raw: &str, max_bytes: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > max_bytes
        || trimmed.contains(['<', '>'])
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn bounded_page_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_PAGE_PATH_BYTES
        || trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn is_profile_card(subtype: i32, weapp_type: Option<i32>) -> bool {
    subtype == app_subtypes::MINI_PROGRAM && weapp_type == Some(1)
}

fn has_non_empty_share_tag(parent: roxmltree::Node<'_, '_>) -> bool {
    parent.children().any(|node| {
        node.is_element()
            && node.tag_name().namespace().is_none()
            && matches!(
                node.tag_name().name().to_ascii_lowercase().as_str(),
                "shareid" | "sharekey" | "share_key"
            )
            && leaf(node).is_some_and(|value| !value.trim().is_empty())
    })
}

fn has_weapp_share_token(app: roxmltree::Node<'_, '_>, weapp: roxmltree::Node<'_, '_>) -> bool {
    if has_non_empty_share_tag(weapp) {
        return true;
    }
    // Dynamic / updatable Mini Program cards (subtype 36 or 33) may carry a share key
    // inside <updatablemsginfo> under <weappinfo> or <appmsg>.
    [weapp, app].into_iter().any(|parent| {
        parent.children().any(|node| {
            node.is_element()
                && node.tag_name().namespace().is_none()
                && node
                    .tag_name()
                    .name()
                    .eq_ignore_ascii_case("updatablemsginfo")
                && has_non_empty_share_tag(node)
        })
    })
}

/// Extract `<weappinfo>` child tags from an `<appmsg>` node.
///
/// XML entities (such as `&amp;` in `<pagepath>`) are decoded once by `roxmltree`, while
/// CDATA contents and percent-encoding are preserved as stored.
pub(crate) fn raw_weapp_tags(app: roxmltree::Node<'_, '_>) -> Option<RawWeappTags> {
    let weapp = child(app, "weappinfo")?;
    Some(RawWeappTags {
        app_id: trimmed_leaf(weapp, "appid"),
        app_username: trimmed_leaf(weapp, "username"),
        page_path: trimmed_leaf(weapp, "pagepath"),
        has_share_token: has_weapp_share_token(app, weapp),
        weapp_type: trimmed_leaf(weapp, "type").and_then(|raw| raw.parse::<i32>().ok()),
    })
}

/// Identity key `(username, pagepath)` shared with `forwards.rs::app_msg_echo_matches`.
pub(crate) fn weapp_echo_key(
    app: roxmltree::Node<'_, '_>,
) -> Option<(Option<String>, Option<String>)> {
    let tags = raw_weapp_tags(app)?;
    Some((tags.app_username, tags.page_path))
}

/// Build the display-safe Mini Program summary returned on every normalized read.
pub(crate) fn parse_summary(
    app: roxmltree::Node<'_, '_>,
    subtype: i32,
    title: Option<&str>,
) -> Option<MessageSummary> {
    let weapp = child(app, "weappinfo")?;
    let app_name = child_display(app, "sourcedisplayname", 256, false)
        .or_else(|| child_display(weapp, "sourcedisplayname", 256, false));
    let title = title.and_then(|value| bounded_display_text(value, 512, false));
    let description = child_display(app, "des", 1024, true).filter(|value| {
        Some(value.as_str()) != title.as_deref() && Some(value.as_str()) != app_name.as_deref()
    });
    if title.is_none() && description.is_none() && app_name.is_none() {
        return None;
    }
    let weapp_type = trimmed_leaf(weapp, "type").and_then(|raw| raw.parse::<i32>().ok());
    Some(MessageSummary::MiniProgram {
        title,
        description,
        app_name,
        is_profile_card: is_profile_card(subtype, weapp_type),
        app_id: None,
        app_username: None,
        page_path: None,
        has_share_token: None,
    })
}

/// Whether `msg` is a candidate Mini Program app message (`49/33` or `49/36`).
pub(crate) fn is_mini_program_message(msg: &wechat_profile::Message) -> bool {
    if msg.message_type != app_subtypes::MESSAGE_TYPE {
        return false;
    }
    let Ok(local_type) = msg.local_type.parse::<u64>() else {
        return false;
    };
    let stored = local_type >> 32;
    matches!(
        i32::try_from(stored),
        Ok(0 | app_subtypes::MINI_PROGRAM | app_subtypes::MINI_PROGRAM_ALTERNATE)
    )
}

fn insert_link_details(summary: &mut Map<String, Value>, details: WeappLinkDetails) {
    if let Some(app_id) = details.app_id {
        summary.insert("appId".into(), json!(app_id));
    }
    if let Some(app_username) = details.app_username {
        summary.insert("appUsername".into(), json!(app_username));
    }
    if let Some(page_path) = details.page_path {
        summary.insert("pagePath".into(), json!(page_path));
    }
    summary.insert("hasShareToken".into(), json!(details.has_share_token));
}

/// Populate `<weappinfo>` link metadata on `value["summary"]` for a single-message read.
///
/// Only top-level `49/33` and `49/36` cards are enriched; quoted cards (`quote.embeddedSummary`)
/// and combined chat histories (`chatHistory.items`) remain display-safe, matching
/// `ContactCard.recipientRef`.
pub(crate) fn enrich_summary(msg: &wechat_profile::Message, value: &mut Value) {
    if !is_mini_program_message(msg) {
        return;
    }
    let Some(raw_content) = msg.content.text.as_deref() else {
        return;
    };
    let stripped =
        strip_group_sender_prefix(msg.peer.as_deref(), msg.sender.as_deref(), raw_content)
            .trim_start();
    let Some(doc) = parse_xml_bounded(stripped, MAX_XML_BYTES) else {
        return;
    };
    let root = doc.root_element();
    if root.tag_name().name() != "msg" || root.tag_name().namespace().is_some() {
        return;
    }
    let Some(app) = child(root, "appmsg") else {
        return;
    };
    let Some(subtype) = child(app, "type")
        .and_then(leaf)
        .and_then(|raw| raw.trim().parse::<i32>().ok())
    else {
        return;
    };
    if !matches!(
        subtype,
        app_subtypes::MINI_PROGRAM | app_subtypes::MINI_PROGRAM_ALTERNATE
    ) {
        return;
    }
    let Ok(local_type) = msg.local_type.parse::<u64>() else {
        return;
    };
    let stored = local_type >> 32;
    if stored != 0 && i32::try_from(stored).ok() != Some(subtype) {
        return;
    }
    let Some(tags) = raw_weapp_tags(app) else {
        return;
    };
    let details = WeappLinkDetails::from_tags(&tags);

    if let Some(summary) = value.get_mut("summary").and_then(Value::as_object_mut) {
        if summary.get("kind").and_then(Value::as_str) != Some("mini_program") {
            return;
        }
        insert_link_details(summary, details);
        return;
    }

    if details.is_empty() {
        return;
    }
    let summary = MessageSummary::MiniProgram {
        title: None,
        description: None,
        app_name: None,
        is_profile_card: is_profile_card(subtype, tags.weapp_type),
        app_id: details.app_id,
        app_username: details.app_username,
        page_path: details.page_path,
        has_share_token: Some(details.has_share_token),
    };
    if let Ok(serialized) = serde_json::to_value(summary) {
        value["summary"] = serialized;
    }
}
