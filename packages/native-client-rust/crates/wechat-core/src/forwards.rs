//! Unified single-message and batch forwarding (`separate` one-by-one and `combine` 49/19).
//!
//! Operational intent state and sealed per-item receipts stay in the sidecar `message_forwards`
//! table (`NativeOperation` with `kind: "message_forward"`). Settled forwarded messages are
//! projected exclusively into the supported official profile via `sync_projection.rs`.
use super::*;
use crate::{
    MediaKind, MediaSendRequest, MediaTransferRequest, MediaVariant, StickerPreparationRequest,
    StickerSendRequest, StickerSendSource,
};
use anyhow::ensure;
use std::collections::BTreeSet;
use ts_rs::TS;
use wechat_protocol::forward::{
    combine_record_xml, forward_app_msg_xml, validate_location_xml, AppMsgSendParams,
    CombineRecordPayload, RecordDataItem, RecordLocationItem, RecordReferMsgItem, RecordWebUrlItem,
    MAX_COMBINE_FORWARD_ITEMS, MAX_FORWARD_APP_MSG_XML_BYTES,
};

const MAX_NOTE_BYTES: usize = 64 * 1024;
const MAX_TITLE_BYTES: usize = 1024;
const MAX_MESSAGE_ID_BYTES: usize = 8192;
const MAX_FORWARD_XML_NODES: u32 = 20_000;
const MEDIA_JOB_POLL_STEP: Duration = Duration::from_millis(50);
const ACCEPTED_PROJECTION_WAIT_LIMIT: Duration = Duration::from_secs(5);

/// How selected messages are forwarded to the destination chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageForwardMode {
    /// Forward each selected message individually in order.
    Separate,
    /// Package selected messages into a single combined chat-history record (`49/19`).
    Combine,
}

/// Request to forward one or more local messages to a single destination chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageForwardRequest {
    /// Target chat ID (`wxid_*`, `@chatroom`, `filehelper`, etc.).
    pub destination: String,
    /// Ordered, non-empty list of local opaque message IDs to forward (1..=100, unique).
    pub message_ids: Vec<String>,
    /// Optional source chat ID guard. When provided, every referenced message must belong to this thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_thread_id: Option<String>,
    /// Forwarding mode (`separate` or `combine`).
    pub mode: MessageForwardMode,
    /// Optional chat-history title override for `combine` mode. Rejected when `mode` is `separate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// Optional trailing comment message sent after the forwarded message(s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
}

impl MessageForwardRequest {
    /// Validate structural constraints on destination, message IDs, mode, title, and note.
    pub fn validate(&self) -> Result<()> {
        ensure!(valid_chat_id(&self.destination), "invalid_forward_request");
        ensure!(
            !self.message_ids.is_empty() && self.message_ids.len() <= MAX_COMBINE_FORWARD_ITEMS,
            "invalid_forward_request"
        );
        let mut seen = BTreeSet::new();
        for id in &self.message_ids {
            ensure!(
                !id.is_empty()
                    && id.len() <= MAX_MESSAGE_ID_BYTES
                    && !id.chars().any(|ch| ch.is_control() || ch.is_whitespace())
                    && seen.insert(id.as_str()),
                "invalid_forward_request"
            );
        }
        if let Some(source) = &self.source_thread_id {
            ensure!(valid_chat_id(source), "invalid_forward_request");
        }
        if let Some(title) = &self.title {
            ensure!(
                self.mode == MessageForwardMode::Combine
                    && !title.trim().is_empty()
                    && title.len() <= MAX_TITLE_BYTES
                    && !title.chars().any(char::is_control),
                "invalid_forward_request"
            );
        }
        if let Some(note) = &self.note {
            ensure!(
                !note.is_empty() && note.len() <= MAX_NOTE_BYTES && !note.contains('\0'),
                "invalid_forward_request"
            );
        }
        Ok(())
    }
}

/// Per-item durable delivery outcome inside a `message_forward` operation result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageForwardItemOutcome {
    /// Zero-based sequential step index within this forward operation.
    pub index: usize,
    /// Step kind: `message`, `combined_record`, or `note`.
    pub kind: String,
    /// Source message IDs represented by this outgoing step (empty for a trailing `note`).
    pub source_message_ids: Vec<String>,
    /// Current item state: `queued`, `submitting`, `accepted`, `failed`, `cancelled`, or `needs_review`.
    pub state: String,
    /// Persisted client message identifier used for submission and correlation.
    pub client_id: String,
    /// Server-assigned message ID once WeChat accepts the step, or null until accepted.
    pub server_id: Option<String>,
    /// Projected local message ID in the official profile once written, or null until projected.
    pub local_message_id: Option<String>,
    /// Machine-readable error code when this item failed or needs review, or null otherwise.
    pub error_code: Option<String>,
}

/// Sanitized public result payload stored in `NativeOperation.result` for `kind: "message_forward"`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageForwardResult {
    /// Target chat ID that received or will receive the forwarded message(s).
    pub destination: String,
    /// Source chat ID guard or resolved source thread when all messages share one thread.
    pub source_thread_id: Option<String>,
    /// Forwarding mode (`separate` or `combine`).
    pub mode: MessageForwardMode,
    /// Ordered source message IDs requested for forwarding.
    pub message_ids: Vec<String>,
    /// True when some steps were accepted while a later step failed, was cancelled, or needs review.
    pub partial: bool,
    /// Aggregate remote submission state: `not_attempted`, `unknown`, `accepted`, `partial`, or `rejected`.
    pub remote_outcome: String,
    /// Official-profile writeback status: `pending`, `complete`, `partial`, or `not_applicable`.
    pub profile_projection: String,
    /// Optional machine-readable error or status code for the overall operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub code: Option<String>,
    /// True when a `needs_review` operation was expired by retention without further network I/O.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review_expired: Option<bool>,
    /// Ordered per-step outcomes matching each outgoing message and optional trailing note.
    pub items: Vec<MessageForwardItemOutcome>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum ForwardStepPayload {
    Text {
        text: String,
        created_at: u32,
        client_id_num: u32,
    },
    ContactCard {
        msg_type: u32,
        xml: String,
        summary: String,
        created_at: u32,
        client_id_num: u32,
    },
    Location {
        xml: String,
        summary: String,
        created_at: u32,
        client_id_num: u32,
    },
    AppMsg {
        subtype: u32,
        wire_xml: String,
        summary: String,
        created_at: u32,
    },
    Media {
        source_message_id: String,
        kind: MediaKind,
        filename: Option<String>,
    },
    Sticker {
        source_message_id: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ForwardStepPlan {
    index: usize,
    kind: String,
    source_message_ids: Vec<String>,
    client_id: String,
    payload: ForwardStepPayload,
}

#[derive(Serialize, Deserialize)]
struct ForwardPlan {
    request: MessageForwardRequest,
    resolved_source_thread: Option<String>,
    own: String,
    uin: u32,
    authorization: [u8; 32],
    owner: String,
    epoch: Option<Vec<u8>>,
    steps: Vec<ForwardStepPlan>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct ForwardStepReceipt {
    state: String,
    server_id: Option<String>,
    local_message_id: Option<String>,
    error_code: Option<String>,
    /// True when the item was already projected by `send_media` / `send_sticker`.
    projected_externally: bool,
    /// Child media/sticker send job ID when delegated to `send_media` / `send_sticker`.
    #[serde(default)]
    media_job_id: Option<String>,
    /// True when an externally projected media/sticker job reached a terminal projection
    /// status (`complete`, `unknown`, `not_applicable`) even without a profile message ID.
    #[serde(default)]
    projection_terminal: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct ForwardReceipts {
    items: Vec<ForwardStepReceipt>,
}

fn valid_chat_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn purpose(id: &str, kind: &str) -> String {
    format!("message-forward:{id}:{kind}")
}

fn is_group_chat(peer: &str) -> bool {
    peer.ends_with("@chatroom") || peer.ends_with("@im.chatroom")
}

fn strip_group_sender_prefix<'a>(
    peer: Option<&str>,
    sender: Option<&str>,
    content: &'a str,
) -> &'a str {
    if !peer.is_some_and(is_group_chat) {
        return content;
    }
    if let Some(sender) = sender {
        if let Some(rest) = content.strip_prefix(&format!("{sender}:\n")) {
            return rest;
        }
    }
    if let Some((prefix, rest)) = content.split_once(":\n") {
        if !prefix.is_empty()
            && prefix.len() <= 256
            && !prefix.contains('<')
            && !prefix
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
            && rest.trim_start().starts_with('<')
        {
            return rest;
        }
    }
    content
}

fn parse_xml_bounded(xml: &str, max_bytes: usize) -> Option<roxmltree::Document<'_>> {
    if xml.is_empty()
        || xml.len() > max_bytes
        || xml.contains('\0')
        || xml.to_ascii_uppercase().contains("<!DOCTYPE")
        || xml.to_ascii_uppercase().contains("<!ENTITY")
    {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_FORWARD_XML_NODES,
            ..Default::default()
        },
    )
    .ok()?;
    if doc
        .descendants()
        .any(|node| node.ancestors().take(40).count() > 38)
    {
        return None;
    }
    Some(doc)
}

fn xml_child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|child| {
        child.is_element() && child.has_tag_name(name) && child.tag_name().namespace().is_none()
    })
}

fn xml_text(node: roxmltree::Node<'_, '_>) -> Option<String> {
    let text: String = node
        .children()
        .filter(|child| child.is_text())
        .filter_map(|child| child.text())
        .collect();
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn xml_field(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    xml_text(xml_child(node, name)?)
}

fn allowed_forward_app_subtype(subtype: u32) -> bool {
    matches!(
        subtype,
        1 | 3
            | 4
            | 5
            | 6
            | 8
            | 19
            | 24
            | 33
            | 36
            | 50
            | 51
            | 53
            | 57
            | 63
            | 68
            | 82
            | 87
            | 92
            | 93
            | 101
            | 105
            | 111
            | 130
            | 132
            | 135
            | 139
    )
}

fn is_game_sticker(xml: &str) -> bool {
    let Some(doc) = parse_xml_bounded(xml.trim(), 128 * 1024) else {
        return false;
    };
    let root = doc.root_element();
    // Regular WeChat stickers routinely include `<gameext type="0" content="0"/>`.
    // Only non-zero `type` values mark interactive game stickers (dice, RPS, etc.).
    if let Some(gameext) = xml_child(root, "gameext") {
        let game_type = gameext.attribute("type").map(str::trim).unwrap_or("");
        if !game_type.is_empty() && game_type.parse::<i32>() != Ok(0) {
            return true;
        }
    }
    let Some(emoji) = xml_child(root, "emoji") else {
        return false;
    };
    let emoji_type = emoji
        .attribute("type")
        .and_then(|value| value.trim().parse::<i32>().ok())
        .unwrap_or(0);
    // Dice / rock-paper-scissors interactive game stickers carry gameext or type=2 with game MD5s.
    let md5 = emoji.attribute("md5").unwrap_or("").to_ascii_lowercase();
    emoji_type == 2
        && matches!(
            md5.as_str(),
            "9bd1281af3a31710a45b84d736363691" | "08f223fa83f1ca34e143d1e580252c7c"
        )
}

fn extract_media_job_message_id(job: &crate::MediaJob) -> Option<String> {
    job.result["messageIds"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|v| v.as_str())
        .or_else(|| job.result["messageId"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn extract_media_job_server_id(job: &crate::MediaJob) -> Option<String> {
    job.server_message_id
        .as_deref()
        .or_else(|| job.result["serverMessageId"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn media_job_projection_status(job: &crate::MediaJob) -> Option<&str> {
    job.result["profileProjection"]
        .as_str()
        .or_else(|| job.result["profileWriteback"].as_str())
}

fn media_job_projection_settled(job: &crate::MediaJob) -> bool {
    if extract_media_job_message_id(job).is_some() {
        return true;
    }
    matches!(
        media_job_projection_status(job),
        Some("complete" | "unknown" | "not_applicable")
    )
}

fn utf8_prefix(value: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

fn sanitize_single_line(value: &str, max_bytes: usize) -> String {
    let cleaned: String = value
        .chars()
        .filter_map(|ch| match ch {
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => None,
            c => Some(c),
        })
        .collect();
    utf8_prefix(cleaned.trim(), max_bytes).to_owned()
}

fn sanitize_multiline(value: &str, max_bytes: usize) -> String {
    let cleaned: String = value
        .chars()
        .filter(|ch| {
            matches!(ch, '\n' | '\r' | '\t')
                || (!ch.is_control() && !matches!(ch, '\u{fffe}' | '\u{ffff}'))
        })
        .collect();
    utf8_prefix(&cleaned, max_bytes).to_owned()
}

fn sanitize_opt_single_line(value: Option<String>, max_bytes: usize) -> Option<String> {
    value
        .map(|v| sanitize_single_line(&v, max_bytes))
        .filter(|v| !v.is_empty())
}

fn sanitize_opt_multiline(value: Option<String>, max_bytes: usize) -> Option<String> {
    value
        .map(|v| sanitize_multiline(&v, max_bytes))
        .filter(|v| !v.trim().is_empty())
}

fn valid_hex32(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (trimmed.len() == 32 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| trimmed.to_ascii_lowercase())
}

fn format_record_time(create_time: i64) -> String {
    chrono::DateTime::from_timestamp(create_time, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "1970-01-01 00:00:00".into())
}

fn data_id_for(op_id: &str, index: usize) -> String {
    let digest = Sha256::digest(format!("fwd-item:{op_id}:{index}").as_bytes());
    format!("{:x}", digest)[..32].to_owned()
}

fn extract_nested_recordinfo(app: roxmltree::Node<'_, '_>, source_xml: &str) -> Option<String> {
    let recorditem = xml_child(app, "recorditem")?;
    if let Some(info) = xml_child(recorditem, "recordinfo") {
        return source_xml.get(info.range()).map(str::to_owned);
    }
    let inner = xml_text(recorditem)?;
    let doc = parse_xml_bounded(&inner, MAX_FORWARD_APP_MSG_XML_BYTES)?;
    let root = doc.root_element();
    if root.has_tag_name("recordinfo") && root.tag_name().namespace().is_none() {
        inner.get(root.range()).map(str::to_owned)
    } else {
        None
    }
}

fn app_session_summary(subtype: u32, title: Option<&str>) -> String {
    let label = match subtype {
        3 => "[Music]",
        4 | 5 => "[Link]",
        6 => "[File]",
        8 => "[Sticker]",
        19 => "[Chat History]",
        24 => "[Note]",
        33 | 36 => "[Mini Program]",
        51 => "[Channels]",
        63 => "[Channels Live]",
        _ => "[App Message]",
    };
    match title.map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => format!("{label} {}", utf8_prefix(t, 200)),
        None => label.to_owned(),
    }
}

fn location_session_summary(card: &crate::LocationCard) -> String {
    match card
        .name
        .as_deref()
        .or(card.address.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(place) => format!("[Location] {}", utf8_prefix(place, 200)),
        None => "[Location]".to_owned(),
    }
}

/// Whether two type-`48` static location XML payloads for the same `(server_id, peer)` represent
/// the same pin, allowing WeChat server normalization of attribute ordering or whitespace.
pub(crate) fn location_echo_matches(
    peer: &str,
    stored_sender: Option<&str>,
    stored_content: &str,
    incoming_sender: Option<&str>,
    incoming_content: &str,
) -> bool {
    let stored_xml = strip_group_sender_prefix(Some(peer), stored_sender, stored_content);
    let incoming_xml = strip_group_sender_prefix(Some(peer), incoming_sender, incoming_content);
    match (
        crate::locations::parse(stored_xml),
        crate::locations::parse(incoming_xml),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Whether two type-`49` application-message XML payloads for the same `(server_id, peer, subtype)`
/// represent the same message, allowing WeChat server normalization of `<fromusername>`,
/// `<extcommoninfo>`, whitespace, or CDATA vs XML-escaped `<recorditem>`.
pub(crate) fn app_msg_echo_matches(
    peer: &str,
    stored_sender: Option<&str>,
    stored_content: &str,
    incoming_sender: Option<&str>,
    incoming_content: &str,
) -> bool {
    let stored_xml = strip_group_sender_prefix(Some(peer), stored_sender, stored_content).trim();
    let incoming_xml =
        strip_group_sender_prefix(Some(peer), incoming_sender, incoming_content).trim();
    let (Some(a_doc), Some(b_doc)) = (
        parse_xml_bounded(stored_xml, MAX_FORWARD_APP_MSG_XML_BYTES),
        parse_xml_bounded(incoming_xml, MAX_FORWARD_APP_MSG_XML_BYTES),
    ) else {
        return false;
    };
    fn find_app<'a, 'input>(
        doc: &'a roxmltree::Document<'input>,
    ) -> Option<roxmltree::Node<'a, 'input>> {
        let root = doc.root_element();
        if root.has_tag_name("msg") && root.tag_name().namespace().is_none() {
            xml_child(root, "appmsg")
        } else {
            None
        }
    }
    let (Some(a), Some(b)) = (find_app(&a_doc), find_app(&b_doc)) else {
        return false;
    };
    let a_type = xml_field(a, "type").and_then(|v| v.parse::<u32>().ok());
    let b_type = xml_field(b, "type").and_then(|v| v.parse::<u32>().ok());
    let (Some(subtype), Some(other)) = (a_type, b_type) else {
        return false;
    };
    if subtype != other {
        return false;
    }
    if xml_field(a, "title") != xml_field(b, "title") {
        return false;
    }
    match subtype {
        19 => {
            let a_render = crate::forwarded::render(stored_xml);
            let b_render = crate::forwarded::render(incoming_xml);
            a_render.is_some() && a_render == b_render
        }
        3..=5 => xml_field(a, "url") == xml_field(b, "url"),
        33 | 36 => {
            let weapp_key = |app: roxmltree::Node<'_, '_>| {
                let info = xml_child(app, "weappinfo")?;
                Some((xml_field(info, "username"), xml_field(info, "pagepath")))
            };
            weapp_key(a) == weapp_key(b)
        }
        51 => {
            let finder_id = |app: roxmltree::Node<'_, '_>| {
                xml_child(app, "finderFeed").and_then(|f| xml_field(f, "objectId"))
            };
            finder_id(a) == finder_id(b)
        }
        63 => {
            let live_id = |app: roxmltree::Node<'_, '_>| {
                xml_child(app, "finderLive").and_then(|f| xml_field(f, "finderObjectId"))
            };
            live_id(a) == live_id(b)
        }
        _ => xml_field(a, "des") == xml_field(b, "des"),
    }
}

fn build_result(
    plan: &ForwardPlan,
    receipts: &ForwardReceipts,
    code: Option<String>,
    review_expired: Option<bool>,
) -> MessageForwardResult {
    let mut items = Vec::with_capacity(plan.steps.len());
    let mut accepted = 0usize;
    let mut projected = 0usize;
    let mut failed = 0usize;
    let mut cancelled = 0usize;
    let mut needs_review = 0usize;
    let mut submitting = 0usize;

    for (idx, step) in plan.steps.iter().enumerate() {
        let receipt = receipts.items.get(idx);
        let state = receipt
            .map(|r| r.state.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("queued")
            .to_owned();
        let server_id = receipt.and_then(|r| r.server_id.clone());
        let local_message_id = receipt.and_then(|r| r.local_message_id.clone());
        let error_code = receipt.and_then(|r| r.error_code.clone());
        match state.as_str() {
            "accepted" => {
                accepted += 1;
                if local_message_id.is_some() || receipt.is_some_and(|r| r.projection_terminal) {
                    projected += 1;
                }
            }
            "failed" => failed += 1,
            "cancelled" => cancelled += 1,
            "needs_review" => needs_review += 1,
            "submitting" => submitting += 1,
            _ => {}
        }
        items.push(MessageForwardItemOutcome {
            index: step.index,
            kind: step.kind.clone(),
            source_message_ids: step.source_message_ids.clone(),
            state,
            client_id: step.client_id.clone(),
            server_id,
            local_message_id,
            error_code,
        });
    }

    let total = plan.steps.len();
    let partial = accepted > 0 && accepted < total;
    let remote_outcome = if accepted == total && total > 0 {
        "accepted"
    } else if accepted > 0 {
        "partial"
    } else if needs_review > 0 || submitting > 0 {
        "unknown"
    } else if failed > 0 {
        "rejected"
    } else {
        "not_attempted"
    }
    .to_owned();

    let profile_projection = if accepted == 0 {
        if failed > 0 || cancelled > 0 || needs_review > 0 {
            "not_applicable"
        } else {
            "pending"
        }
    } else if projected == accepted {
        "complete"
    } else if projected > 0 {
        "partial"
    } else {
        "pending"
    }
    .to_owned();

    MessageForwardResult {
        destination: plan.request.destination.clone(),
        source_thread_id: plan
            .request
            .source_thread_id
            .clone()
            .or_else(|| plan.resolved_source_thread.clone()),
        mode: plan.request.mode,
        message_ids: plan.request.message_ids.clone(),
        partial,
        remote_outcome,
        profile_projection,
        code,
        review_expired,
        items,
    }
}

fn contact_display_name(reader: &wechat_profile::ProfileReader, username: &str) -> String {
    if let Ok(contact) = reader.contact(username) {
        for candidate in [
            contact.nickname.as_deref(),
            contact.remark.as_deref(),
            Some(contact.label.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            let trimmed = candidate.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    username.to_owned()
}

#[expect(clippy::too_many_lines)]
fn build_combine_data_item(
    op_id: &str,
    index: usize,
    msg: &wechat_profile::Message,
    own_username: &str,
    reader: &wechat_profile::ProfileReader,
) -> Result<(RecordDataItem, String)> {
    let peer = msg.peer.as_deref();
    let sender_id = msg
        .sender
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| (msg.outgoing == Some(true)).then_some(own_username))
        .or(peer)
        .unwrap_or(own_username);
    let source_name = {
        let cleaned = sanitize_single_line(&contact_display_name(reader, sender_id), 512);
        if cleaned.is_empty() {
            sanitize_single_line(sender_id, 256)
        } else {
            cleaned
        }
    };
    let source_time = format_record_time(msg.create_time);
    let real_chat_name = peer
        .filter(|p| is_group_chat(p) && valid_chat_id(p))
        .map(str::to_owned);
    let raw_content = msg.content.text.as_deref().unwrap_or("");
    let content = strip_group_sender_prefix(peer, msg.sender.as_deref(), raw_content);

    let mut item = RecordDataItem {
        data_id: data_id_for(op_id, index),
        source_name: source_name.clone(),
        source_time,
        from_user: valid_chat_id(sender_id).then(|| sender_id.to_owned()),
        real_chat_name,
        src_msg_local_id: sanitize_opt_single_line(Some(msg.id.local_id.clone()), 64),
        src_msg_create_time: u64::try_from(msg.create_time.max(0)).unwrap_or(0),
        from_new_msg_id: sanitize_opt_single_line(msg.server_message_id.clone(), 64),
        ..Default::default()
    };

    let preview: String;
    match msg.message_type {
        1 => {
            let text = sanitize_multiline(content, 64 * 1024);
            ensure!(!text.is_empty(), "unsupported_forward_message_type");
            item.datatype = 1;
            item.data_desc = Some(text.clone());
            preview = sanitize_single_line(&text, 120);
        }
        3 => {
            item.datatype = 2;
            item.data_fmt = Some("jpg".into());
            item.cdn_encry_ver = Some(1);
            if let Some(doc) = parse_xml_bounded(content.trim(), 256 * 1024) {
                if let Some(img) = xml_child(doc.root_element(), "img") {
                    item.cdn_data_url = sanitize_opt_single_line(
                        img.attribute("cdnmidimgurl")
                            .or_else(|| img.attribute("cdnbigimgurl"))
                            .map(str::to_owned),
                        8192,
                    );
                    item.cdn_data_key =
                        sanitize_opt_single_line(img.attribute("aeskey").map(str::to_owned), 128);
                    item.cdn_thumb_url = sanitize_opt_single_line(
                        img.attribute("cdnthumburl").map(str::to_owned),
                        8192,
                    );
                    item.cdn_thumb_key = sanitize_opt_single_line(
                        img.attribute("cdnthumbaeskey")
                            .or_else(|| img.attribute("aeskey"))
                            .map(str::to_owned),
                        128,
                    );
                    item.data_size = img
                        .attribute("length")
                        .or_else(|| img.attribute("hdlength"))
                        .and_then(|v| v.parse::<u64>().ok());
                    item.thumb_size = img
                        .attribute("cdnthumblength")
                        .and_then(|v| v.parse::<u64>().ok());
                    item.full_md5 = img.attribute("md5").and_then(valid_hex32);
                }
            }
            ensure!(
                item.cdn_data_url.is_some() || item.cdn_thumb_url.is_some(),
                "unsupported_combine_message_type"
            );
            preview = "[Image]".into();
        }
        42 | 67 => {
            bail!("unsupported_combine_message_type");
        }
        43 => {
            item.datatype = 4;
            item.data_fmt = Some("mp4".into());
            item.cdn_encry_ver = Some(1);
            if let Some(doc) = parse_xml_bounded(content.trim(), 256 * 1024) {
                if let Some(video) = xml_child(doc.root_element(), "videomsg") {
                    item.cdn_data_url = sanitize_opt_single_line(
                        video.attribute("cdnvideourl").map(str::to_owned),
                        8192,
                    );
                    item.cdn_data_key =
                        sanitize_opt_single_line(video.attribute("aeskey").map(str::to_owned), 128);
                    item.cdn_thumb_url = sanitize_opt_single_line(
                        video.attribute("cdnthumburl").map(str::to_owned),
                        8192,
                    );
                    item.cdn_thumb_key = sanitize_opt_single_line(
                        video
                            .attribute("cdnthumbaeskey")
                            .or_else(|| video.attribute("aeskey"))
                            .map(str::to_owned),
                        128,
                    );
                    item.data_size = video
                        .attribute("length")
                        .and_then(|v| v.parse::<u64>().ok());
                    item.thumb_size = video
                        .attribute("cdnthumblength")
                        .and_then(|v| v.parse::<u64>().ok());
                    item.duration = video
                        .attribute("playlength")
                        .and_then(|v| v.parse::<u32>().ok());
                    item.full_md5 = video.attribute("md5").and_then(valid_hex32);
                }
            }
            ensure!(
                item.cdn_data_url.is_some() || item.cdn_thumb_url.is_some(),
                "unsupported_combine_message_type"
            );
            preview = "[Video]".into();
        }
        47 => {
            ensure!(
                !is_game_sticker(content),
                "unsupported_forward_message_type"
            );
            item.datatype = 37;
            item.data_desc = Some("[Sticker]".into());
            if let Some(doc) = parse_xml_bounded(content.trim(), 128 * 1024) {
                if let Some(emoji) = xml_child(doc.root_element(), "emoji") {
                    item.full_md5 = emoji.attribute("md5").and_then(valid_hex32);
                    item.cdn_data_url = sanitize_opt_single_line(
                        emoji.attribute("cdnurl").map(str::to_owned),
                        8192,
                    );
                    item.cdn_data_key =
                        sanitize_opt_single_line(emoji.attribute("aeskey").map(str::to_owned), 128);
                    item.data_size = emoji.attribute("len").and_then(|v| v.parse::<u64>().ok());
                }
            }
            ensure!(
                item.full_md5.is_some() || item.cdn_data_url.is_some(),
                "unsupported_combine_message_type"
            );
            preview = "[Sticker]".into();
        }
        48 => {
            let loc = crate::locations::parse(content.trim())
                .context("unsupported_forward_message_type")?;
            item.datatype = 6;
            item.data_title = sanitize_opt_multiline(loc.name.clone(), 16 * 1024);
            item.data_desc = sanitize_opt_multiline(loc.address.clone(), 64 * 1024);
            item.location = Some(RecordLocationItem {
                lng: loc.longitude.to_string(),
                lat: loc.latitude.to_string(),
                scale: loc.scale,
                label: sanitize_opt_single_line(loc.address.clone(), 4096),
                poiname: sanitize_opt_single_line(loc.name.clone(), 4096),
                poiid: sanitize_opt_single_line(loc.poi_id.clone(), 1024),
            });
            preview = sanitize_single_line(&location_session_summary(&loc), 120);
        }
        49 => {
            let trimmed = content.trim();
            let doc = parse_xml_bounded(trimmed, MAX_FORWARD_APP_MSG_XML_BYTES)
                .context("unsupported_forward_message_type")?;
            let root = doc.root_element();
            let app = if root.has_tag_name("msg") && root.tag_name().namespace().is_none() {
                xml_child(root, "appmsg").context("unsupported_forward_message_type")?
            } else {
                bail!("unsupported_forward_message_type");
            };
            let subtype: u32 = xml_field(app, "type")
                .and_then(|v| v.parse().ok())
                .filter(|v| *v > 0)
                .context("unsupported_forward_message_type")?;
            ensure!(
                allowed_forward_app_subtype(subtype),
                "unsupported_forward_message_type"
            );
            // Enforce disableforward on all app messages.
            let disabled = xml_child(app, "disableforward")
                .or_else(|| {
                    xml_child(app, "weappinfo").and_then(|w| xml_child(w, "disableforward"))
                })
                .and_then(xml_text)
                .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE"));
            ensure!(!disabled, "forward_disabled");

            let title = sanitize_opt_multiline(xml_field(app, "title"), 16 * 1024);
            let des = sanitize_opt_multiline(xml_field(app, "des"), 64 * 1024);
            let url = sanitize_opt_single_line(xml_field(app, "url"), 8192);
            match subtype {
                1 => {
                    let body = title.or(des).context("unsupported_forward_message_type")?;
                    item.datatype = 1;
                    item.data_desc = Some(body.clone());
                    preview = sanitize_single_line(&body, 120);
                }
                57 => {
                    let body = title.context("unsupported_forward_message_type")?;
                    item.datatype = 1;
                    item.data_desc = Some(body.clone());
                    if let Some(refer) = xml_child(app, "refermsg") {
                        if let (Some(svrid), Some(msg_type)) = (
                            sanitize_opt_single_line(xml_field(refer, "svrid"), 64),
                            xml_field(refer, "type").and_then(|v| v.parse::<i32>().ok()),
                        ) {
                            item.refer_msg = Some(RecordReferMsgItem {
                                content: sanitize_multiline(
                                    &xml_field(refer, "content").unwrap_or_default(),
                                    4096,
                                ),
                                svrid,
                                display_name: sanitize_single_line(
                                    &xml_field(refer, "displayname").unwrap_or_default(),
                                    256,
                                ),
                                msg_type,
                            });
                        }
                    }
                    preview = sanitize_single_line(&body, 120);
                }
                3 => {
                    item.datatype = 7;
                    item.data_title = title.clone();
                    item.data_desc = des;
                    item.link = url;
                    preview =
                        sanitize_single_line(&app_session_summary(subtype, title.as_deref()), 120);
                }
                4 | 5 => {
                    item.datatype = 5;
                    item.data_title = title.clone();
                    item.data_desc = des.clone();
                    item.link = url.clone();
                    if let Some(clean_url) = url {
                        item.web_url = Some(RecordWebUrlItem {
                            page_title: title.clone().unwrap_or_default(),
                            page_desc: des.unwrap_or_default(),
                            clean_url,
                            page_thumb_url: sanitize_opt_single_line(
                                xml_field(app, "thumburl"),
                                8192,
                            ),
                        });
                    }
                    preview =
                        sanitize_single_line(&app_session_summary(subtype, title.as_deref()), 120);
                }
                6 => {
                    item.datatype = 8;
                    item.data_title = title.clone();
                    item.cdn_encry_ver = Some(1);
                    if let Some(attach) = xml_child(app, "appattach") {
                        item.data_fmt = sanitize_opt_single_line(xml_field(attach, "fileext"), 64);
                        item.cdn_data_url =
                            sanitize_opt_single_line(xml_field(attach, "cdnattachurl"), 8192);
                        item.cdn_data_key =
                            sanitize_opt_single_line(xml_field(attach, "aeskey"), 128);
                        item.data_size =
                            xml_field(attach, "totallen").and_then(|v| v.parse::<u64>().ok());
                    }
                    item.full_md5 = xml_field(app, "md5").and_then(|v| valid_hex32(&v));
                    ensure!(
                        item.cdn_data_url.is_some() || item.cdn_thumb_url.is_some(),
                        "unsupported_combine_message_type"
                    );
                    preview =
                        sanitize_single_line(&app_session_summary(subtype, title.as_deref()), 120);
                }
                8 => {
                    item.datatype = 37;
                    item.data_desc = Some("[Sticker]".into());
                    if let Some(attach) = xml_child(app, "appattach") {
                        item.cdn_data_url =
                            sanitize_opt_single_line(xml_field(attach, "cdnattachurl"), 8192);
                        item.cdn_data_key =
                            sanitize_opt_single_line(xml_field(attach, "aeskey"), 128);
                        item.cdn_thumb_url =
                            sanitize_opt_single_line(xml_field(attach, "cdnthumburl"), 8192);
                        item.cdn_thumb_key = sanitize_opt_single_line(
                            xml_field(attach, "cdnthumbaeskey")
                                .or_else(|| xml_field(attach, "aeskey")),
                            128,
                        );
                        item.data_size =
                            xml_field(attach, "totallen").and_then(|v| v.parse::<u64>().ok());
                        item.full_md5 =
                            xml_field(attach, "emoticonmd5").and_then(|v| valid_hex32(&v));
                    }
                    if item.full_md5.is_none() {
                        item.full_md5 = xml_field(app, "md5").and_then(|v| valid_hex32(&v));
                    }
                    ensure!(
                        item.full_md5.is_some() || item.cdn_data_url.is_some(),
                        "unsupported_combine_message_type"
                    );
                    preview = "[Sticker]".into();
                }
                19 => {
                    item.datatype = 17;
                    item.data_title = title.clone().or_else(|| Some("Chat History".into()));
                    item.data_desc = des;
                    item.nested_record_xml = extract_nested_recordinfo(app, trimmed);
                    preview = app_session_summary(subtype, title.as_deref());
                }
                24 => {
                    item.datatype = 21;
                    item.data_title = title.clone();
                    item.data_desc = des;
                    preview = app_session_summary(subtype, title.as_deref());
                }
                33 | 36 => {
                    item.datatype = 19;
                    item.data_title = title.clone();
                    item.data_desc = des;
                    if let Some(weapp) = xml_child(app, "weappinfo") {
                        if let Some(slice) = trimmed.get(weapp.range()) {
                            item.preserved_child_xml = Some(slice.to_owned());
                        }
                    }
                    preview = app_session_summary(subtype, title.as_deref());
                }
                51 => {
                    item.datatype = 22;
                    item.data_title = title.clone();
                    item.data_desc = des;
                    if let Some(finder) = xml_child(app, "finderFeed") {
                        if let Some(slice) = trimmed.get(finder.range()) {
                            item.preserved_child_xml = Some(slice.to_owned());
                        }
                    }
                    preview = app_session_summary(subtype, title.as_deref());
                }
                63 => {
                    item.datatype = 23;
                    item.data_title = title.clone();
                    item.data_desc = des;
                    if let Some(live) = xml_child(app, "finderLive") {
                        if let Some(slice) = trimmed.get(live.range()) {
                            item.preserved_child_xml = Some(slice.to_owned());
                        }
                    }
                    preview = app_session_summary(subtype, title.as_deref());
                }
                _ => {
                    if let Some(link) = url {
                        item.datatype = 5;
                        item.data_title = title.clone();
                        item.data_desc = des;
                        item.link = Some(link);
                    } else {
                        item.datatype = 1;
                        item.data_desc = Some(
                            title
                                .clone()
                                .or(des)
                                .unwrap_or_else(|| app_session_summary(subtype, None)),
                        );
                    }
                    preview = app_session_summary(subtype, title.as_deref());
                }
            }
        }
        _ => bail!("unsupported_forward_message_type"),
    }

    let preview = sanitize_single_line(&preview, 120);
    Ok((item, format!("{source_name}: {preview}")))
}

impl Core {
    /// Look up an existing `message_forward` operation by its original `Idempotency-Key`.
    pub fn forward_by_key(&self, account: &str, key: &str) -> Result<Operation> {
        let Some(record) = self.store.message_forward_by_key(account, key, None)? else {
            bail!("forward_not_found");
        };
        Ok(record.operation)
    }

    /// Admit and execute a unified message-forward operation (`separate` or `combine`),
    /// returning a durable `NativeOperation` (`kind: "message_forward"`).
    pub async fn forward_messages(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: MessageForwardRequest,
    ) -> Result<Operation> {
        self.forward_messages_with_scope(account, key, request, true)
            .await
    }

    /// Admit and execute a unified message-forward operation while enforcing whether the
    /// caller holds `media` scope for downloading and forwarding attachments or stickers.
    pub async fn forward_messages_with_scope(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: MessageForwardRequest,
        allow_media: bool,
    ) -> Result<Operation> {
        ensure!(!self.stopping.load(Ordering::Acquire), "service_stopping");
        request.validate()?;
        ensure!(
            !key.is_empty() && key.len() <= 200 && !key.chars().any(char::is_control),
            "invalid_idempotency_key"
        );
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account_owned = account.to_owned();
        let key_owned = key.to_owned();
        let (op, created) = blocking(move || {
            let _guard = guard;
            core.admit_forward(&account_owned, &key_owned, request, allow_media)
        })
        .await?;
        if created {
            let cancel = Arc::new(AtomicBool::new(false));
            self.cancels
                .lock()
                .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?
                .insert(op.id.clone(), cancel.clone());
            let core = self.clone();
            let account_id = op.account_id.clone();
            let op_id = op.id.clone();
            tokio::spawn(async move {
                let result = core.execute_forward(&account_id, &op_id, cancel).await;
                if let Ok(mut cancels) = core.cancels.lock() {
                    cancels.remove(&op_id);
                }
                if let Err(error) = result {
                    let code = error.to_string();
                    if let Ok(guard) = core.lock_account(&account_id).await {
                        let c = core.clone();
                        let a = account_id.clone();
                        let i = op_id.clone();
                        let _ = blocking(move || {
                            let _guard = guard;
                            c.hold_forward(&a, &i, Some(&code))
                        })
                        .await;
                    }
                }
            });
        }
        Ok(op)
    }

    /// Cancel an unsubmitted forward operation synchronously, or signal a running multi-item
    /// forward to cancel remaining unstarted items.
    pub(crate) fn cancel_message_forward(&self, account: &str, id: &str) -> Result<Operation> {
        let record = self.store.message_forward(account, id)?;
        if record.phase == "queued" && record.step == 0 {
            if let Ok(cancels) = self.cancels.lock() {
                if let Some(flag) = cancels.get(id) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            return self.store.cancel_message_forward(account, id);
        }
        if matches!(record.phase.as_str(), "queued" | "submitting" | "received") {
            let (plan, _) = self.load_forward_plan(&record)?;
            // In `queued`, `record.step` has not started submission yet; in `submitting`/`received`,
            // `record.step` is already in flight so only steps after it can be cancelled.
            let has_unstarted_step = if record.phase == "queued" {
                record.step < plan.steps.len()
            } else {
                record.step + 1 < plan.steps.len()
            };
            if has_unstarted_step {
                if let Ok(cancels) = self.cancels.lock() {
                    if let Some(flag) = cancels.get(id) {
                        flag.store(true, Ordering::SeqCst);
                        return Ok(record.operation);
                    }
                }
            }
        }
        bail!("operation_cannot_cancel")
    }

    fn authorized_forward_admission(&self, account: &str) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
        let cipher = self
            .store
            .runtime(account, "account-state")?
            .context("auth_required")?;
        let epoch = self.store.runtime(account, "logout-epoch")?;
        ensure!(
            self.store
                .saved_login_authorization_current(account, &cipher, epoch.as_deref())?
                && self.store.runtime(account, "desired")?.as_deref() == Some(b"connected")
                && self
                    .store
                    .runtime(account, "validated-generation")?
                    .as_deref()
                    == Some(self.ownership_generation.as_bytes()),
            "auth_required"
        );
        Ok((cipher, epoch))
    }

    #[expect(clippy::too_many_lines)]
    fn admit_forward(
        &self,
        account: &str,
        key: &str,
        request: MessageForwardRequest,
        allow_media: bool,
    ) -> Result<(Operation, bool)> {
        let hash = digest(&serde_json::to_vec(&request)?);
        // Replay check BEFORE auth/profile reads so an already admitted key stays idempotent
        // even if source messages later change or are removed.
        if let Some(old) = self
            .store
            .message_forward_by_key(account, key, Some(&hash))?
        {
            return Ok((old.operation, false));
        }
        let (_cipher, epoch) = self.authorized_forward_admission(account)?;
        let state = self.account_state(account)?;
        let auth_hash = authorization(&state)?;
        let reader = self.profile_reader_owned(account)?;

        // Load and validate every referenced source message from the canonical official profile.
        let mut messages = Vec::with_capacity(request.message_ids.len());
        let mut peers = BTreeSet::new();
        for opaque_id in &request.message_ids {
            let source_id = crate::source_message_id(opaque_id)?;
            let msg = reader
                .message(&source_id, Some(&state.own_username))
                .map_err(|_| anyhow::anyhow!("message_not_found"))?;
            let peer = msg
                .peer
                .as_deref()
                .filter(|p| !p.is_empty())
                .context("message_not_found")?;
            if let Some(expected_thread) = &request.source_thread_id {
                ensure!(peer == expected_thread, "forward_source_thread_mismatch");
            }
            if let Some(sid) = msg.server_message_id.as_deref() {
                if self.store.recall_marker(account, peer, sid)?.is_some() {
                    bail!("message_recalled");
                }
            }
            // Type 10002 / recalled marker rows are not forwardable.
            ensure!(msg.message_type != 10002, "message_recalled");
            peers.insert(peer.to_owned());
            messages.push((opaque_id.clone(), msg));
        }

        let resolved_source_thread = if peers.len() == 1 {
            peers.into_iter().next()
        } else {
            None
        };
        let op_id = uuid::Uuid::new_v4().to_string();
        let base_time = wechat_protocol::wire::unix_time()?;
        let mut steps = Vec::new();

        match request.mode {
            MessageForwardMode::Separate => {
                for (step_idx, (opaque_id, msg)) in messages.iter().enumerate() {
                    let client_num = wechat_protocol::wire::client_message_id(
                        format!("{account}:{key}:{step_idx}").as_bytes(),
                    )
                    .max(1);
                    let created_at = base_time.saturating_add(step_idx as u32);
                    let peer = msg.peer.as_deref();
                    let raw_content = msg.content.text.as_deref().unwrap_or("");
                    let content =
                        strip_group_sender_prefix(peer, msg.sender.as_deref(), raw_content);
                    let (client_id, payload) = match msg.message_type {
                        1 => {
                            ensure!(
                                !content.is_empty() && content.len() <= MAX_NOTE_BYTES,
                                "unsupported_forward_message_type"
                            );
                            (
                                client_num.to_string(),
                                ForwardStepPayload::Text {
                                    text: content.to_owned(),
                                    created_at,
                                    client_id_num: client_num,
                                },
                            )
                        }
                        3 => (
                            format!("fwd_{}_{}", op_id.replace('-', ""), step_idx),
                            ForwardStepPayload::Media {
                                source_message_id: opaque_id.clone(),
                                kind: MediaKind::Image,
                                filename: None,
                            },
                        ),
                        42 | 67 => {
                            let parsed = crate::contact_cards::parse_contact_card_detail(
                                msg.message_type,
                                content,
                            )
                            .context("unsupported_forward_message_type")?;
                            ensure!(
                                parsed.card_kind != crate::ContactCardKind::Wecom,
                                "unsupported_forward_message_type"
                            );
                            let trimmed = content.trim();
                            ensure!(
                                !trimmed.is_empty()
                                    && trimmed.len() <= 64 * 1024
                                    && !trimmed.contains('\0'),
                                "unsupported_forward_message_type"
                            );
                            let summary = crate::contact_cards::session_summary_for_card(
                                msg.message_type,
                                trimmed,
                            );
                            (
                                client_num.to_string(),
                                ForwardStepPayload::ContactCard {
                                    msg_type: u32::try_from(msg.message_type)
                                        .context("unsupported_forward_message_type")?,
                                    xml: trimmed.to_owned(),
                                    summary,
                                    created_at,
                                    client_id_num: client_num,
                                },
                            )
                        }
                        43 => (
                            format!("fwd_{}_{}", op_id.replace('-', ""), step_idx),
                            ForwardStepPayload::Media {
                                source_message_id: opaque_id.clone(),
                                kind: MediaKind::Video,
                                filename: None,
                            },
                        ),
                        47 => {
                            ensure!(
                                !is_game_sticker(content),
                                "unsupported_forward_message_type"
                            );
                            (
                                format!("fwd_{}_{}", op_id.replace('-', ""), step_idx),
                                ForwardStepPayload::Sticker {
                                    source_message_id: opaque_id.clone(),
                                },
                            )
                        }
                        48 => {
                            let validated = validate_location_xml(content)
                                .map_err(|_| anyhow::anyhow!("unsupported_forward_message_type"))?;
                            let parsed = crate::locations::parse(&validated)
                                .context("unsupported_forward_message_type")?;
                            (
                                client_num.to_string(),
                                ForwardStepPayload::Location {
                                    xml: validated,
                                    summary: location_session_summary(&parsed),
                                    created_at,
                                    client_id_num: client_num,
                                },
                            )
                        }
                        49 => {
                            let trimmed = content.trim();
                            let doc = parse_xml_bounded(trimmed, MAX_FORWARD_APP_MSG_XML_BYTES)
                                .context("unsupported_forward_message_type")?;
                            let root = doc.root_element();
                            let app = if root.has_tag_name("msg")
                                && root.tag_name().namespace().is_none()
                            {
                                xml_child(root, "appmsg")
                                    .context("unsupported_forward_message_type")?
                            } else {
                                bail!("unsupported_forward_message_type");
                            };
                            let subtype: u32 = xml_field(app, "type")
                                .and_then(|v| v.parse().ok())
                                .filter(|v| *v > 0)
                                .context("unsupported_forward_message_type")?;
                            ensure!(
                                allowed_forward_app_subtype(subtype),
                                "unsupported_forward_message_type"
                            );
                            let disabled = xml_child(app, "disableforward")
                                .or_else(|| {
                                    xml_child(app, "weappinfo")
                                        .and_then(|w| xml_child(w, "disableforward"))
                                })
                                .and_then(xml_text)
                                .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE"));
                            ensure!(!disabled, "forward_disabled");
                            match subtype {
                                57 => {
                                    let reply_text = xml_field(app, "title")
                                        .context("unsupported_forward_message_type")?;
                                    ensure!(
                                        reply_text.len() <= MAX_NOTE_BYTES,
                                        "forward_payload_too_large"
                                    );
                                    (
                                        client_num.to_string(),
                                        ForwardStepPayload::Text {
                                            text: reply_text,
                                            created_at,
                                            client_id_num: client_num,
                                        },
                                    )
                                }
                                6 => {
                                    let filename = xml_field(app, "title");
                                    (
                                        format!("fwd_{}_{}", op_id.replace('-', ""), step_idx),
                                        ForwardStepPayload::Media {
                                            source_message_id: opaque_id.clone(),
                                            kind: MediaKind::File,
                                            filename,
                                        },
                                    )
                                }
                                8 => (
                                    format!("fwd_{}_{}", op_id.replace('-', ""), step_idx),
                                    ForwardStepPayload::Sticker {
                                        source_message_id: opaque_id.clone(),
                                    },
                                ),
                                _ => {
                                    let (checked_subtype, wire_xml) =
                                        forward_app_msg_xml(&state.own_username, trimmed)?;
                                    let title = xml_field(app, "title");
                                    (
                                        format!("fwd_{}_{}", op_id.replace('-', ""), step_idx),
                                        ForwardStepPayload::AppMsg {
                                            subtype: checked_subtype,
                                            wire_xml,
                                            summary: app_session_summary(
                                                checked_subtype,
                                                title.as_deref(),
                                            ),
                                            created_at,
                                        },
                                    )
                                }
                            }
                        }
                        _ => bail!("unsupported_forward_message_type"),
                    };
                    steps.push(ForwardStepPlan {
                        index: step_idx,
                        kind: "message".into(),
                        source_message_ids: vec![opaque_id.clone()],
                        client_id,
                        payload,
                    });
                }
            }
            MessageForwardMode::Combine => {
                let mut record_items = Vec::with_capacity(messages.len());
                let mut preview_lines = Vec::new();
                for (idx, (_, msg)) in messages.iter().enumerate() {
                    let (item, line) =
                        build_combine_data_item(&op_id, idx, msg, &state.own_username, &reader)?;
                    if preview_lines.len() < 4 {
                        preview_lines.push(line);
                    }
                    record_items.push(item);
                }
                let is_chatroom = resolved_source_thread.as_deref().is_some_and(is_group_chat);
                let raw_title = if let Some(override_title) = &request.title {
                    override_title.trim().to_owned()
                } else if is_chatroom {
                    "Chat History for Group Chats".into()
                } else if let Some(peer) = resolved_source_thread.as_deref() {
                    let own_name = contact_display_name(&reader, &state.own_username);
                    let peer_name = contact_display_name(&reader, peer);
                    format!("Chat History for {own_name} and {peer_name}")
                } else {
                    "Chat History".into()
                };
                let title = {
                    let cleaned = sanitize_single_line(&raw_title, MAX_TITLE_BYTES);
                    if cleaned.is_empty() {
                        "Chat History".into()
                    } else {
                        cleaned
                    }
                };
                let description = sanitize_multiline(&preview_lines.join("\n"), 2000);
                let payload = CombineRecordPayload {
                    title: title.clone(),
                    description,
                    is_chat_room: is_chatroom,
                    fav_create_time: u64::from(base_time),
                    items: record_items,
                };
                let wire_xml = combine_record_xml(&state.own_username, &payload)?;
                steps.push(ForwardStepPlan {
                    index: 0,
                    kind: "combined_record".into(),
                    source_message_ids: request.message_ids.clone(),
                    client_id: format!("fwd_{}_0", op_id.replace('-', "")),
                    payload: ForwardStepPayload::AppMsg {
                        subtype: 19,
                        wire_xml,
                        summary: app_session_summary(19, Some(&title)),
                        created_at: base_time,
                    },
                });
            }
        }

        if let Some(note) = &request.note {
            let note_idx = steps.len();
            let client_num = wechat_protocol::wire::client_message_id(
                format!("{account}:{key}:note:{note_idx}").as_bytes(),
            )
            .max(1);
            steps.push(ForwardStepPlan {
                index: note_idx,
                kind: "note".into(),
                source_message_ids: vec![],
                client_id: client_num.to_string(),
                payload: ForwardStepPayload::Text {
                    text: note.clone(),
                    created_at: base_time.saturating_add(note_idx as u32),
                    client_id_num: client_num,
                },
            });
        }

        if !allow_media
            && steps.iter().any(|s| {
                matches!(
                    s.payload,
                    ForwardStepPayload::Media { .. } | ForwardStepPayload::Sticker { .. }
                )
            })
        {
            bail!("forbidden");
        }

        let receipts = ForwardReceipts {
            items: steps
                .iter()
                .map(|_| ForwardStepReceipt {
                    state: "queued".into(),
                    ..Default::default()
                })
                .collect(),
        };
        let plan = ForwardPlan {
            request,
            resolved_source_thread,
            own: state.own_username.clone(),
            uin: state.uin,
            authorization: auth_hash,
            owner: self.ownership_generation.clone(),
            epoch,
            steps,
        };
        let result = build_result(&plan, &receipts, None, None);
        let stamp = now();
        let op = Operation {
            id: op_id.clone(),
            account_id: account.into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: serde_json::to_value(&result)?,
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        let sealed_request = self.vault.seal(
            account,
            &purpose(&op_id, "request"),
            &serde_json::to_vec(&plan)?,
        )?;
        let sealed_receipts = self.vault.seal(
            account,
            &purpose(&op_id, "receipts"),
            &serde_json::to_vec(&receipts)?,
        )?;
        self.store
            .create_message_forward(&op, key, &hash, &sealed_request, &sealed_receipts)
    }

    fn load_forward_plan(
        &self,
        record: &wechat_store::StoredMessageForward,
    ) -> Result<(ForwardPlan, ForwardReceipts)> {
        let account = &record.operation.account_id;
        let id = &record.operation.id;
        let plan: ForwardPlan = serde_json::from_slice(&self.vault.open_record(
            account,
            &purpose(id, "request"),
            &record.encrypted_request,
        )?)?;
        let receipts: ForwardReceipts = serde_json::from_slice(&self.vault.open_record(
            account,
            &purpose(id, "receipts"),
            &record.encrypted_receipts,
        )?)?;
        ensure!(
            record.operation.kind == "message_forward" && receipts.items.len() == plan.steps.len(),
            "forward_operation_identity_conflict"
        );
        Ok((plan, receipts))
    }

    fn hold_forward(&self, account: &str, id: &str, code: Option<&str>) -> Result<Operation> {
        let record = self.store.message_forward(account, id)?;
        if !matches!(
            record.phase.as_str(),
            "queued" | "submitting" | "received" | "projecting"
        ) {
            return Ok(record.operation);
        }
        let (plan, mut receipts) = self.load_forward_plan(&record)?;
        let mut op = record.operation;
        let any_accepted = receipts.items.iter().any(|item| item.state == "accepted");
        let phase = if record.phase == "queued" && !any_accepted {
            for item in &mut receipts.items {
                if item.state == "queued" {
                    item.state = "failed".into();
                    item.error_code = Some(code.unwrap_or("forward_operation_interrupted").into());
                }
            }
            "failed"
        } else {
            // `begin_forward_step` records `submitting` in `operations.result_json` while the
            // sealed receipt for `record.step` still reads `queued`. Preserve uncertainty for
            // that in-flight step unless `receive_forward_step` already sealed its reply.
            if matches!(record.phase.as_str(), "submitting" | "received") {
                if let Some(in_flight) = receipts.items.get_mut(record.step) {
                    if matches!(in_flight.state.as_str(), "queued" | "submitting") {
                        in_flight.state = "needs_review".into();
                        in_flight.error_code =
                            Some(code.unwrap_or("submission_outcome_unknown").into());
                    }
                }
            }
            for item in &mut receipts.items {
                if item.state == "submitting" {
                    item.state = "needs_review".into();
                    item.error_code = Some(code.unwrap_or("submission_outcome_unknown").into());
                } else if item.state == "queued" {
                    item.state = "cancelled".into();
                }
            }
            "needs_review"
        };
        let sealed = self.vault.seal(
            account,
            &purpose(id, "receipts"),
            &serde_json::to_vec(&receipts)?,
        )?;
        self.store.update_forward_receipts(account, id, &sealed)?;
        let result = build_result(
            &plan,
            &receipts,
            Some(code.unwrap_or("forward_operation_interrupted").into()),
            None,
        );
        op.state = phase.into();
        op.result = serde_json::to_value(&result)?;
        op.updated_at = now();
        self.store
            .advance_message_forward(&op, phase, record.step)?;
        Ok(op)
    }
}

fn pick_forward_cached_asset(assets: &[crate::MediaAsset]) -> Option<crate::MediaAsset> {
    let preferred = [
        MediaVariant::Original,
        MediaVariant::Standard,
        MediaVariant::Normal,
        MediaVariant::Best,
    ];
    for variant in preferred {
        if let Some(asset) = assets
            .iter()
            .find(|a| a.state == "available" && a.variant == variant)
        {
            return Some(asset.clone());
        }
    }
    None
}

fn pick_forward_download_candidates(assets: &[crate::MediaAsset]) -> Vec<crate::MediaAsset> {
    let mut out = Vec::new();
    for variant in [
        MediaVariant::Original,
        MediaVariant::Standard,
        MediaVariant::Normal,
    ] {
        for asset in assets.iter().filter(|a| {
            a.variant == variant && !matches!(a.state.as_str(), "expired" | "unsupported")
        }) {
            out.push(asset.clone());
        }
    }
    out
}

impl Core {
    async fn resolve_source_media_asset(
        self: &Arc<Self>,
        account: &str,
        source_message_id: &str,
        cancel: &AtomicBool,
    ) -> Result<crate::MediaAsset> {
        // First check if a full (non-thumbnail) asset is already cached locally.
        let assets = {
            let core = self.clone();
            let account = account.to_owned();
            let msg_id = source_message_id.to_owned();
            blocking(move || core.media_assets(&account, &msg_id)).await?
        };
        if let Some(cached) = pick_forward_cached_asset(&assets) {
            return Ok(cached);
        }
        // Otherwise trigger a download of an explicit non-thumbnail variant so a cached
        // thumbnail never short-circuits `MediaVariant::Best`.
        let candidates = pick_forward_download_candidates(&assets);
        ensure!(!candidates.is_empty(), "forward_media_unavailable");
        for candidate in candidates {
            if cancel.load(Ordering::SeqCst) {
                bail!("cancelled");
            }
            if self.stopping.load(Ordering::Acquire) {
                bail!("forward_operation_interrupted");
            }
            let guard = self.lock_account(account).await?;
            let job = {
                let core = self.clone();
                let account = account.to_owned();
                let msg_id = source_message_id.to_owned();
                let candidate_id = candidate.id.clone();
                let candidate_variant = candidate.variant;
                blocking(move || {
                    let _guard = guard;
                    core.start_media_transfer(
                        &account,
                        MediaTransferRequest {
                            message_id: msg_id,
                            asset_id: Some(candidate_id),
                            quality: candidate_variant,
                        },
                    )
                })
                .await
            };
            let Ok(job) = job else {
                continue;
            };
            let job = self.wait_media_job(account, &job.id, cancel).await?;
            if job.state == "cancelled" || cancel.load(Ordering::SeqCst) {
                bail!("cancelled");
            }
            if self.stopping.load(Ordering::Acquire) {
                bail!("forward_operation_interrupted");
            }
            if job.state != "available" {
                continue;
            }
            let Some(asset_id) = job.asset_id else {
                continue;
            };
            let core = self.clone();
            let account_s = account.to_owned();
            if let Ok(asset) = blocking(move || core.media_asset(&account_s, &asset_id)).await {
                if asset.variant != MediaVariant::Thumbnail {
                    return Ok(asset);
                }
            }
        }
        bail!("forward_media_unavailable")
    }

    async fn wait_media_job(
        self: &Arc<Self>,
        account: &str,
        job_id: &str,
        cancel: &AtomicBool,
    ) -> Result<crate::MediaJob> {
        let mut cancel_sent = false;
        let mut accepted_since: Option<Instant> = None;
        loop {
            let job = {
                let core = self.clone();
                let account = account.to_owned();
                let job_id = job_id.to_owned();
                blocking(move || core.media_job(&account, &job_id)).await?
            };
            if job.state == "accepted" {
                if media_job_projection_settled(&job) {
                    return Ok(job);
                }
                let started = *accepted_since.get_or_insert_with(Instant::now);
                if started.elapsed() >= ACCEPTED_PROJECTION_WAIT_LIMIT {
                    return Ok(job);
                }
            } else if !matches!(job.state.as_str(), "queued" | "running") {
                return Ok(job);
            }
            if self.stopping.load(Ordering::Acquire) {
                return Ok(job);
            }
            if cancel.load(Ordering::SeqCst)
                && !cancel_sent
                && matches!(job.state.as_str(), "queued" | "running")
            {
                cancel_sent = true;
                let core = self.clone();
                let account = account.to_owned();
                let job_id = job_id.to_owned();
                let _ = blocking(move || core.cancel_media_job(&account, &job_id)).await;
            }
            tokio::time::sleep(MEDIA_JOB_POLL_STEP).await;
        }
    }

    #[expect(clippy::too_many_lines)]
    async fn execute_forward(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        cancel: Arc<AtomicBool>,
    ) -> Result<()> {
        let _op_guard = self.lock_operation(account, "message_forward").await?;
        let record = {
            let core = self.clone();
            let account = account.to_owned();
            let id = id.to_owned();
            blocking(move || core.store.message_forward(&account, &id)).await?
        };
        if record.phase != "queued" {
            return Ok(());
        }
        let start_step = record.step;
        let (plan, mut receipts) = {
            let core = self.clone();
            blocking(move || core.load_forward_plan(&record)).await?
        };

        let mut overall_code: Option<String> = None;
        let mut stop_state: Option<&'static str> = None;

        for idx in start_step..plan.steps.len() {
            let step = &plan.steps[idx];

            // Honor user cancellation vs daemon shutdown BEFORE starting the next unstarted step.
            if cancel.load(Ordering::SeqCst) {
                for item in receipts.items.iter_mut().skip(idx) {
                    if item.state == "queued" {
                        item.state = "cancelled".into();
                    }
                }
                overall_code = Some("cancelled".into());
                stop_state = Some("cancelled");
                break;
            }
            if self.stopping.load(Ordering::Acquire) {
                bail!("forward_operation_interrupted");
            }

            // For media/sticker steps, fetch & stage verified bytes BEFORE fencing `submitting`,
            // so a missing/expired source fails cleanly without marking remote submission unknown.
            let prepared_source = match &step.payload {
                ForwardStepPayload::Media {
                    source_message_id,
                    kind,
                    filename,
                } => {
                    let asset = match self
                        .resolve_source_media_asset(account, source_message_id, &cancel)
                        .await
                    {
                        Ok(asset) => asset,
                        Err(err) => {
                            if err.to_string() == "forward_operation_interrupted"
                                || (self.stopping.load(Ordering::Acquire)
                                    && !cancel.load(Ordering::SeqCst))
                            {
                                bail!("forward_operation_interrupted");
                            }
                            if cancel.load(Ordering::SeqCst) || err.to_string() == "cancelled" {
                                for item in receipts.items.iter_mut().skip(idx) {
                                    if item.state == "queued" {
                                        item.state = "cancelled".into();
                                    }
                                }
                                overall_code = Some("cancelled".into());
                                stop_state = Some("cancelled");
                            } else {
                                receipts.items[idx].state = "failed".into();
                                receipts.items[idx].error_code =
                                    Some("forward_media_unavailable".into());
                                for rest in receipts.items.iter_mut().skip(idx + 1) {
                                    if rest.state == "queued" {
                                        rest.state = "cancelled".into();
                                    }
                                }
                                overall_code = Some("forward_media_unavailable".into());
                                stop_state = Some("failed");
                            }
                            break;
                        }
                    };
                    if cancel.load(Ordering::SeqCst) {
                        for item in receipts.items.iter_mut().skip(idx) {
                            if item.state == "queued" {
                                item.state = "cancelled".into();
                            }
                        }
                        overall_code = Some("cancelled".into());
                        stop_state = Some("cancelled");
                        break;
                    }
                    if self.stopping.load(Ordering::Acquire) {
                        bail!("forward_operation_interrupted");
                    }
                    let core = self.clone();
                    let account_s = account.to_owned();
                    let asset_id = asset.id.clone();
                    let media_kind = *kind;
                    let fallback_name = match kind {
                        MediaKind::Image => "forwarded-image.jpg",
                        MediaKind::Video => "forwarded-video.mp4",
                        MediaKind::File => "forwarded-file.bin",
                        MediaKind::Voice => "forwarded-voice.silk",
                        MediaKind::Sticker => "forwarded-sticker.gif",
                    }
                    .to_owned();
                    let desired_name = filename
                        .clone()
                        .or(asset.filename.clone())
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 255
                                && s != "."
                                && s != ".."
                                && !s.contains(['/', '\\'])
                                && !s.chars().any(char::is_control)
                        })
                        .unwrap_or(fallback_name);
                    let source = blocking(move || -> Result<String> {
                        let mut stream =
                            core.media_content_stream(&account_s, &asset_id, |_, _| None)?;
                        let uploaded = if media_kind == MediaKind::Image
                            && stream.content_type == "image/x-wxgf"
                        {
                            use std::io::Read;
                            let mut raw = Vec::new();
                            stream
                                .body
                                .take(crate::MAX_ORDINARY_SOURCE_BYTES as u64 + 1)
                                .read_to_end(&mut raw)?;
                            ensure!(
                                raw.len() <= crate::MAX_ORDINARY_SOURCE_BYTES,
                                "forward_media_unavailable"
                            );
                            let decoded = wechat_media::wxgf_preview(&raw)?;
                            let upload_name = match decoded.inspection.content_type.as_str() {
                                "image/png" => "forwarded-image.png",
                                "image/gif" => "forwarded-image.gif",
                                _ => "forwarded-image.jpg",
                            };
                            core.upload_source(
                                &account_s,
                                upload_name,
                                &decoded.inspection.content_type,
                                &decoded.bytes,
                            )?
                        } else {
                            core.upload_source_stream(
                                &account_s,
                                &desired_name,
                                &stream.content_type,
                                &mut stream.body,
                            )?
                        };
                        Ok(uploaded.id)
                    })
                    .await;
                    match source {
                        Ok(source_id) => Some((source_id, None)),
                        Err(_) => {
                            receipts.items[idx].state = "failed".into();
                            receipts.items[idx].error_code =
                                Some("forward_media_unavailable".into());
                            for rest in receipts.items.iter_mut().skip(idx + 1) {
                                if rest.state == "queued" {
                                    rest.state = "cancelled".into();
                                }
                            }
                            overall_code = Some("forward_media_unavailable".into());
                            stop_state = Some("failed");
                            break;
                        }
                    }
                }
                ForwardStepPayload::Sticker { source_message_id } => {
                    let asset = match self
                        .resolve_source_media_asset(account, source_message_id, &cancel)
                        .await
                    {
                        Ok(asset) => asset,
                        Err(err) => {
                            if err.to_string() == "forward_operation_interrupted"
                                || (self.stopping.load(Ordering::Acquire)
                                    && !cancel.load(Ordering::SeqCst))
                            {
                                bail!("forward_operation_interrupted");
                            }
                            if cancel.load(Ordering::SeqCst) || err.to_string() == "cancelled" {
                                for item in receipts.items.iter_mut().skip(idx) {
                                    if item.state == "queued" {
                                        item.state = "cancelled".into();
                                    }
                                }
                                overall_code = Some("cancelled".into());
                                stop_state = Some("cancelled");
                            } else {
                                receipts.items[idx].state = "failed".into();
                                receipts.items[idx].error_code =
                                    Some("forward_media_unavailable".into());
                                for rest in receipts.items.iter_mut().skip(idx + 1) {
                                    if rest.state == "queued" {
                                        rest.state = "cancelled".into();
                                    }
                                }
                                overall_code = Some("forward_media_unavailable".into());
                                stop_state = Some("failed");
                            }
                            break;
                        }
                    };
                    if cancel.load(Ordering::SeqCst) {
                        for item in receipts.items.iter_mut().skip(idx) {
                            if item.state == "queued" {
                                item.state = "cancelled".into();
                            }
                        }
                        overall_code = Some("cancelled".into());
                        stop_state = Some("cancelled");
                        break;
                    }
                    if self.stopping.load(Ordering::Acquire) {
                        bail!("forward_operation_interrupted");
                    }
                    let uploaded_source_id = {
                        let core = self.clone();
                        let account_s = account.to_owned();
                        let asset_id = asset.id.clone();
                        blocking(move || -> Result<String> {
                            let mut stream =
                                core.media_content_stream(&account_s, &asset_id, |_, _| None)?;
                            let uploaded = if stream.content_type == "image/x-wxgf" {
                                use std::io::Read;
                                let mut raw = Vec::new();
                                stream
                                    .body
                                    .take(crate::MAX_STICKER_IMAGE_SOURCE_BYTES as u64 + 1)
                                    .read_to_end(&mut raw)?;
                                ensure!(
                                    raw.len() <= crate::MAX_STICKER_IMAGE_SOURCE_BYTES,
                                    "forward_media_unavailable"
                                );
                                let decoded = wechat_media::wxgf_preview(&raw)?;
                                core.upload_source(
                                    &account_s,
                                    "forwarded-sticker.jpg",
                                    &decoded.inspection.content_type,
                                    &decoded.bytes,
                                )?
                            } else {
                                core.upload_source_stream(
                                    &account_s,
                                    "forwarded-sticker.gif",
                                    &stream.content_type,
                                    &mut stream.body,
                                )?
                            };
                            Ok(uploaded.id)
                        })
                        .await
                    };
                    let uploaded_source_id = match uploaded_source_id {
                        Ok(source_id) => source_id,
                        Err(_) => {
                            receipts.items[idx].state = "failed".into();
                            receipts.items[idx].error_code =
                                Some("forward_media_unavailable".into());
                            for rest in receipts.items.iter_mut().skip(idx + 1) {
                                if rest.state == "queued" {
                                    rest.state = "cancelled".into();
                                }
                            }
                            overall_code = Some("forward_media_unavailable".into());
                            stop_state = Some("failed");
                            break;
                        }
                    };
                    let prep_job = {
                        let guard = self.lock_account(account).await?;
                        let core = self.clone();
                        let account_s = account.to_owned();
                        let prep_key = format!("__fwdprep:{id}:{idx}");
                        let source_id_for_cleanup = uploaded_source_id.clone();
                        blocking(move || -> Result<crate::MediaJob> {
                            let _guard = guard;
                            match core.prepare_sticker(
                                &account_s,
                                &prep_key,
                                StickerPreparationRequest {
                                    source_id: uploaded_source_id,
                                    fit: true,
                                    max_edge: None,
                                    fps: None,
                                    trim: None,
                                },
                            ) {
                                Ok(job) => Ok(job),
                                Err(err) => {
                                    let _ = core
                                        .store
                                        .delete_media_source(&account_s, &source_id_for_cleanup);
                                    Err(err)
                                }
                            }
                        })
                        .await
                    };
                    let prep_job = match prep_job {
                        Ok(job) => self.wait_media_job(account, &job.id, &cancel).await?,
                        Err(_) => {
                            receipts.items[idx].state = "failed".into();
                            receipts.items[idx].error_code =
                                Some("forward_media_unavailable".into());
                            for rest in receipts.items.iter_mut().skip(idx + 1) {
                                if rest.state == "queued" {
                                    rest.state = "cancelled".into();
                                }
                            }
                            overall_code = Some("forward_media_unavailable".into());
                            stop_state = Some("failed");
                            break;
                        }
                    };
                    if prep_job.state != "available" {
                        if self.stopping.load(Ordering::Acquire) && !cancel.load(Ordering::SeqCst) {
                            bail!("forward_operation_interrupted");
                        }
                        if prep_job.state == "cancelled" || cancel.load(Ordering::SeqCst) {
                            for item in receipts.items.iter_mut().skip(idx) {
                                if item.state == "queued" {
                                    item.state = "cancelled".into();
                                }
                            }
                            overall_code = Some("cancelled".into());
                            stop_state = Some("cancelled");
                        } else {
                            receipts.items[idx].state = "failed".into();
                            receipts.items[idx].error_code =
                                Some("forward_media_unavailable".into());
                            for rest in receipts.items.iter_mut().skip(idx + 1) {
                                if rest.state == "queued" {
                                    rest.state = "cancelled".into();
                                }
                            }
                            overall_code = Some("forward_media_unavailable".into());
                            stop_state = Some("failed");
                        }
                        break;
                    }
                    Some((String::new(), Some(prep_job.id)))
                }
                _ => None,
            };

            // Fence account authorization right before submitting this step.
            let fenced = {
                let guard = self.lock_account(account).await?;
                let core = self.clone();
                let account_s = account.to_owned();
                let id_s = id.to_owned();
                let expected_auth = plan.authorization;
                let expected_own = plan.own.clone();
                let expected_uin = plan.uin;
                let expected_owner = plan.owner.clone();
                let expected_epoch = plan.epoch.clone();
                blocking(move || -> Result<bool> {
                    let _guard = guard;
                    let state = core.account_state(&account_s)?;
                    let expected = core
                        .store
                        .runtime(&account_s, "account-state")?
                        .context("auth_required")?;
                    ensure!(
                        expected_owner == core.ownership_generation
                            && authorization(&state)? == expected_auth
                            && expected_own == state.own_username
                            && expected_uin == state.uin
                            && core.store.runtime(&account_s, "logout-epoch")? == expected_epoch,
                        "authorization_generation_changed"
                    );
                    core.store.begin_forward_step(
                        &account_s,
                        &id_s,
                        idx,
                        &expected,
                        expected_epoch.as_deref(),
                        &expected_owner,
                    )
                })
                .await
            };

            let began = match fenced {
                Ok(began) => began,
                Err(error) => {
                    if let Some((source_id, _)) = prepared_source.filter(|(s, _)| !s.is_empty()) {
                        let core = self.clone();
                        let account_s = account.to_owned();
                        let _ = blocking(move || {
                            core.store.delete_media_source(&account_s, &source_id)
                        })
                        .await;
                    }
                    let code = error.to_string();
                    receipts.items[idx].state = "failed".into();
                    receipts.items[idx].error_code = Some(code.clone());
                    for rest in receipts.items.iter_mut().skip(idx + 1) {
                        if rest.state == "queued" {
                            rest.state = "cancelled".into();
                        }
                    }
                    overall_code = Some(code);
                    stop_state = Some("failed");
                    break;
                }
            };
            if !began {
                if let Some((source_id, _)) = prepared_source.filter(|(s, _)| !s.is_empty()) {
                    let core = self.clone();
                    let account_s = account.to_owned();
                    let _ =
                        blocking(move || core.store.delete_media_source(&account_s, &source_id))
                            .await;
                }
                return Ok(());
            }

            // Submit ONCE according to step kind (never retry uncertain outcomes).
            let step_receipt = match &step.payload {
                ForwardStepPayload::Media { kind, .. } => {
                    let (source_id, _) = prepared_source.unwrap_or_default();
                    let send_key = format!("__fwd:{id}:{idx}");
                    let destination = plan.request.destination.clone();
                    let media_kind = *kind;
                    let job = {
                        let guard = self.lock_account(account).await?;
                        let core = self.clone();
                        let account_s = account.to_owned();
                        let source_id_for_cleanup = source_id.clone();
                        blocking(move || {
                            let _guard = guard;
                            match core.send_media(
                                &account_s,
                                &send_key,
                                MediaSendRequest {
                                    thread_id: destination,
                                    kind: media_kind,
                                    source_id,
                                    standard_source_id: None,
                                    thumbnail_source_id: None,
                                    play_seconds: None,
                                    duration_ms: None,
                                    video_quality: None,
                                    image_quality: None,
                                },
                            ) {
                                Ok(job) => Ok(job),
                                Err(err) => {
                                    if !source_id_for_cleanup.is_empty() {
                                        let _ = core.store.delete_media_source(
                                            &account_s,
                                            &source_id_for_cleanup,
                                        );
                                    }
                                    Err(err)
                                }
                            }
                        })
                        .await
                    };
                    match job {
                        Ok(job) => {
                            let done = self.wait_media_job(account, &job.id, &cancel).await?;
                            match done.state.as_str() {
                                "accepted" => {
                                    let local_message_id = extract_media_job_message_id(&done);
                                    let projection_terminal = media_job_projection_settled(&done);
                                    ForwardStepReceipt {
                                        state: "accepted".into(),
                                        server_id: extract_media_job_server_id(&done),
                                        local_message_id,
                                        error_code: None,
                                        projected_externally: true,
                                        media_job_id: Some(job.id),
                                        projection_terminal,
                                    }
                                }
                                "failed" => ForwardStepReceipt {
                                    state: "failed".into(),
                                    server_id: None,
                                    local_message_id: None,
                                    error_code: Some(
                                        done.reason.unwrap_or_else(|| "service_rejected".into()),
                                    ),
                                    projected_externally: true,
                                    media_job_id: Some(job.id),
                                    projection_terminal: false,
                                },
                                "cancelled" => ForwardStepReceipt {
                                    state: "cancelled".into(),
                                    server_id: None,
                                    local_message_id: None,
                                    error_code: Some("cancelled".into()),
                                    projected_externally: true,
                                    media_job_id: Some(job.id),
                                    projection_terminal: false,
                                },
                                _ => ForwardStepReceipt {
                                    state: "needs_review".into(),
                                    server_id: extract_media_job_server_id(&done),
                                    local_message_id: None,
                                    error_code: Some(
                                        done.reason
                                            .unwrap_or_else(|| "submission_outcome_unknown".into()),
                                    ),
                                    projected_externally: true,
                                    media_job_id: Some(job.id),
                                    projection_terminal: false,
                                },
                            }
                        }
                        Err(error) => ForwardStepReceipt {
                            state: "failed".into(),
                            server_id: None,
                            local_message_id: None,
                            error_code: Some(error.to_string()),
                            projected_externally: true,
                            media_job_id: None,
                            projection_terminal: false,
                        },
                    }
                }
                ForwardStepPayload::Sticker { .. } => {
                    let (_, preparation_id) = prepared_source.unwrap_or_default();
                    let preparation_id = preparation_id.unwrap_or_default();
                    let send_key = format!("__fwd:{id}:{idx}");
                    let destination = plan.request.destination.clone();
                    let job = {
                        let guard = self.lock_account(account).await?;
                        let core = self.clone();
                        let account_s = account.to_owned();
                        blocking(move || {
                            let _guard = guard;
                            core.send_sticker(
                                &account_s,
                                &send_key,
                                StickerSendRequest {
                                    kind: crate::StickerSendKind::Sticker,
                                    thread_id: destination,
                                    source: StickerSendSource::Prepared { preparation_id },
                                },
                            )
                        })
                        .await
                    };
                    match job {
                        Ok(job) => {
                            let done = self.wait_media_job(account, &job.id, &cancel).await?;
                            match done.state.as_str() {
                                "accepted" | "available" => {
                                    let local_message_id = extract_media_job_message_id(&done);
                                    let projection_terminal = media_job_projection_settled(&done);
                                    ForwardStepReceipt {
                                        state: "accepted".into(),
                                        server_id: extract_media_job_server_id(&done),
                                        local_message_id,
                                        error_code: None,
                                        projected_externally: true,
                                        media_job_id: Some(job.id),
                                        projection_terminal,
                                    }
                                }
                                "failed" => ForwardStepReceipt {
                                    state: "failed".into(),
                                    server_id: None,
                                    local_message_id: None,
                                    error_code: Some(
                                        done.reason.unwrap_or_else(|| "service_rejected".into()),
                                    ),
                                    projected_externally: true,
                                    media_job_id: Some(job.id),
                                    projection_terminal: false,
                                },
                                "cancelled" => ForwardStepReceipt {
                                    state: "cancelled".into(),
                                    server_id: None,
                                    local_message_id: None,
                                    error_code: Some("cancelled".into()),
                                    projected_externally: true,
                                    media_job_id: Some(job.id),
                                    projection_terminal: false,
                                },
                                _ => ForwardStepReceipt {
                                    state: "needs_review".into(),
                                    server_id: extract_media_job_server_id(&done),
                                    local_message_id: None,
                                    error_code: Some(
                                        done.reason
                                            .unwrap_or_else(|| "submission_outcome_unknown".into()),
                                    ),
                                    projected_externally: true,
                                    media_job_id: Some(job.id),
                                    projection_terminal: false,
                                },
                            }
                        }
                        Err(error) => ForwardStepReceipt {
                            state: "failed".into(),
                            server_id: None,
                            local_message_id: None,
                            error_code: Some(error.to_string()),
                            projected_externally: true,
                            media_job_id: None,
                            projection_terminal: false,
                        },
                    }
                }
                _ => {
                    let guard = self.lock_account(account).await?;
                    let core = self.clone();
                    let account_s = account.to_owned();
                    let destination = plan.request.destination.clone();
                    let step_clone = step.clone();
                    blocking(move || -> Result<ForwardStepReceipt> {
                        let mut permit = crate::account_network::AccountNetworkPermit {
                            guard: Some(guard),
                            runtime: tokio::runtime::Handle::current(),
                        };
                        let mut state = core.account_state(&account_s)?;
                        let expected = core
                            .store
                            .runtime(&account_s, "account-state")?
                            .context("auth_required")?;
                        let fence = core.session_fence(&account_s)?;
                        let desired = core.store.runtime(&account_s, "desired")?;
                        let native = core.account_upstream(&account_s)?;

                        let outcome: Result<(bool, bool, Option<String>)> =
                            permit.transfer(&core, &account_s, || match &step_clone.payload {
                                ForwardStepPayload::Text {
                                    text,
                                    created_at,
                                    client_id_num,
                                } => Ok(native
                                    .send_text(
                                        &mut state,
                                        &destination,
                                        text,
                                        *created_at,
                                        *client_id_num,
                                    )
                                    .map(|r| {
                                        (
                                            r.accepted,
                                            r.returned_destination_matches
                                                && r.returned_client_id_matches,
                                            r.server_message_id,
                                        )
                                    })),
                                ForwardStepPayload::ContactCard {
                                    msg_type,
                                    xml,
                                    created_at,
                                    client_id_num,
                                    ..
                                } => Ok(native
                                    .send_contact_card(
                                        &mut state,
                                        &destination,
                                        xml,
                                        *msg_type,
                                        *created_at,
                                        *client_id_num,
                                    )
                                    .map(|r| {
                                        (
                                            r.accepted,
                                            r.returned_destination_matches
                                                && r.returned_client_id_matches,
                                            r.server_message_id,
                                        )
                                    })),
                                ForwardStepPayload::Location {
                                    xml,
                                    created_at,
                                    client_id_num,
                                    ..
                                } => Ok(native
                                    .send_location(
                                        &mut state,
                                        &destination,
                                        xml,
                                        *created_at,
                                        *client_id_num,
                                    )
                                    .map(|r| {
                                        (
                                            r.accepted,
                                            r.returned_destination_matches
                                                && r.returned_client_id_matches,
                                            r.server_message_id,
                                        )
                                    })),
                                ForwardStepPayload::AppMsg {
                                    subtype,
                                    wire_xml,
                                    created_at,
                                    ..
                                } => {
                                    let params = AppMsgSendParams {
                                        destination: destination.clone(),
                                        client_id: step_clone.client_id.clone(),
                                        created_at: *created_at,
                                        subtype: *subtype,
                                        content_xml: wire_xml.clone(),
                                        md5: None,
                                        file_type: None,
                                        msg_forward_type: 2,
                                    };
                                    Ok(native.send_app_msg(&mut state, &params).map(|r| {
                                        (
                                            r.status
                                                == wechat_protocol::media_send::SendStatus::ServerAccepted,
                                            r.client_id_matches == Some(true),
                                            r.server_message_id,
                                        )
                                    }))
                                }
                                _ => unreachable!(),
                            })?;

                        let _ = core.save_network_state(
                            &account_s,
                            &state,
                            &expected,
                            &fence,
                            desired.as_deref(),
                        );

                        Ok(match outcome {
                            Ok((true, true, Some(server_id))) => ForwardStepReceipt {
                                state: "accepted".into(),
                                server_id: Some(server_id),
                                local_message_id: None,
                                error_code: None,
                                projected_externally: false,
                                media_job_id: None,
                                projection_terminal: false,
                            },
                            Ok((false, _, _)) => ForwardStepReceipt {
                                state: "failed".into(),
                                server_id: None,
                                local_message_id: None,
                                error_code: Some("service_rejected".into()),
                                projected_externally: false,
                                media_job_id: None,
                                projection_terminal: false,
                            },
                            _ => ForwardStepReceipt {
                                state: "needs_review".into(),
                                server_id: None,
                                local_message_id: None,
                                error_code: Some("submission_outcome_unknown".into()),
                                projected_externally: false,
                                media_job_id: None,
                                projection_terminal: false,
                            },
                        })
                    })
                    .await?
                }
            };

            // Seal the receipt BEFORE projecting into the official profile.
            receipts.items[idx] = step_receipt.clone();
            {
                let core = self.clone();
                let account_s = account.to_owned();
                let id_s = id.to_owned();
                let sealed = self.vault.seal(
                    account,
                    &purpose(id, "receipts"),
                    &serde_json::to_vec(&receipts)?,
                )?;
                blocking(move || {
                    core.store
                        .receive_forward_step(&account_s, &id_s, idx, &sealed)
                })
                .await?;
            }

            if step_receipt.state == "accepted" {
                // Project into the official profile (for direct protocol sends).
                if !step_receipt.projected_externally {
                    let guard = self.lock_account(account).await?;
                    let core = self.clone();
                    let account_s = account.to_owned();
                    let id_s = id.to_owned();
                    let destination = plan.request.destination.clone();
                    let step_clone = step.clone();
                    let server_id = step_receipt.server_id.clone().unwrap_or_default();
                    let projected = blocking(move || -> Result<String> {
                        let _guard = guard;
                        core.project_forward_step(
                            &account_s,
                            &id_s,
                            &destination,
                            &step_clone,
                            &server_id,
                        )
                    })
                    .await;
                    if let Ok(local_id) = projected {
                        receipts.items[idx].local_message_id = Some(local_id);
                        let sealed = self.vault.seal(
                            account,
                            &purpose(id, "receipts"),
                            &serde_json::to_vec(&receipts)?,
                        )?;
                        let core = self.clone();
                        let account_s = account.to_owned();
                        let id_s = id.to_owned();
                        let _ = blocking(move || {
                            core.store
                                .update_forward_receipts(&account_s, &id_s, &sealed)
                        })
                        .await;
                    }
                }

                // Advance step to `queued` for the next item, or finish on the final step.
                let next_step = idx + 1;
                if next_step < plan.steps.len() {
                    let result = build_result(&plan, &receipts, None, None);
                    let result_json = serde_json::to_value(&result)?;
                    let core = self.clone();
                    let account_s = account.to_owned();
                    let id_s = id.to_owned();
                    blocking(move || -> Result<()> {
                        let mut op = core.store.message_forward(&account_s, &id_s)?.operation;
                        op.state = "running".into();
                        op.result = result_json;
                        op.updated_at = now();
                        core.store
                            .advance_message_forward(&op, "queued", next_step)?;
                        Ok(())
                    })
                    .await?;
                }
            } else {
                // Stop on failure, cancellation, or uncertain outcome; cancel unstarted remaining steps.
                for rest in receipts.items.iter_mut().skip(idx + 1) {
                    if rest.state == "queued" {
                        rest.state = "cancelled".into();
                    }
                }
                overall_code = step_receipt.error_code.clone();
                stop_state = Some(match step_receipt.state.as_str() {
                    "needs_review" => "needs_review",
                    "cancelled" => "cancelled",
                    _ => "failed",
                });
                break;
            }
        }

        // Persist updated sealed receipts on early stop (including pre-submission breaks)
        // before finalizing the operation state so local repair never sees stale `queued` items.
        let sealed_on_stop = if stop_state.is_some() {
            Some(self.vault.seal(
                account,
                &purpose(id, "receipts"),
                &serde_json::to_vec(&receipts)?,
            )?)
        } else {
            None
        };

        // Finalize operation state.
        let final_result = build_result(&plan, &receipts, overall_code, None);
        let (final_phase, final_state) = match stop_state {
            Some("needs_review") => ("needs_review", "needs_review"),
            Some("cancelled") => ("cancelled", "cancelled"),
            Some(_) => ("failed", "failed"),
            None => {
                if final_result.profile_projection == "complete" {
                    ("succeeded", "succeeded")
                } else {
                    ("projecting", "running")
                }
            }
        };
        let final_result_json = serde_json::to_value(&final_result)?;
        let core = self.clone();
        let account_s = account.to_owned();
        let id_s = id.to_owned();
        blocking(move || -> Result<()> {
            if let Some(sealed) = sealed_on_stop {
                let _ = core
                    .store
                    .update_forward_receipts(&account_s, &id_s, &sealed);
            }
            let current = core.store.message_forward(&account_s, &id_s)?;
            let mut op = current.operation;
            op.state = final_state.into();
            op.result = final_result_json;
            op.updated_at = now();
            core.store
                .advance_message_forward(&op, final_phase, current.step)?;
            Ok(())
        })
        .await?;
        Ok(())
    }

    fn project_forward_step(
        &self,
        account: &str,
        op_id: &str,
        destination: &str,
        step: &ForwardStepPlan,
        server_id: &str,
    ) -> Result<String> {
        let receipt = format!("forward-projection:{op_id}:{}", step.index);
        let source = match &step.payload {
            ForwardStepPayload::Text {
                text, created_at, ..
            } => self.project_accepted_text(
                account,
                destination,
                text,
                u64::from(*created_at),
                server_id,
                &receipt,
            )?,
            ForwardStepPayload::ContactCard {
                msg_type,
                xml,
                summary,
                created_at,
                ..
            } => self.project_accepted_media(
                account,
                destination,
                *msg_type,
                xml,
                summary,
                u64::from(*created_at),
                server_id,
                &receipt,
            )?,
            ForwardStepPayload::Location {
                xml,
                summary,
                created_at,
                ..
            } => self.project_accepted_media(
                account,
                destination,
                48,
                xml,
                summary,
                u64::from(*created_at),
                server_id,
                &receipt,
            )?,
            ForwardStepPayload::AppMsg {
                wire_xml,
                summary,
                created_at,
                ..
            } => self.project_accepted_media(
                account,
                destination,
                49,
                &crate::xml_writer::wrap_msg(wire_xml),
                summary,
                u64::from(*created_at),
                server_id,
                &receipt,
            )?,
            ForwardStepPayload::Media { .. } | ForwardStepPayload::Sticker { .. } => {
                bail!("forward_step_projected_externally")
            }
        };
        crate::message_id(&source)
    }

    /// Repair locally owned accepted forward receipts that have not finished official-profile
    /// projection yet. Uses only already persisted receipts and never sends network requests.
    #[expect(clippy::too_many_lines)]
    pub(crate) fn repair_message_forwards(&self, account: &str) -> Result<usize> {
        let mut repaired = 0usize;
        for record in self.store.projecting_message_forwards(account)? {
            let id = record.operation.id.clone();
            let Ok((plan, mut receipts)) = self.load_forward_plan(&record) else {
                continue;
            };
            let mut changed = false;
            // Reconcile unsealed step states (`queued`/`submitting`) from `operations.result_json`
            // so startup recovery updates (`needs_review`/`cancelled`/`failed`) are never reverted
            // when re-running local projection repair, while preserving any sealed reply receipt.
            if let Some(op_items) = record
                .operation
                .result
                .get("items")
                .and_then(|v| v.as_array())
            {
                for (idx, item) in op_items.iter().enumerate() {
                    if idx >= receipts.items.len() {
                        break;
                    }
                    if matches!(receipts.items[idx].state.as_str(), "queued" | "submitting") {
                        if let Some(op_state) = item.get("state").and_then(|v| v.as_str()) {
                            if matches!(op_state, "needs_review" | "cancelled" | "failed") {
                                receipts.items[idx].state = op_state.to_owned();
                                if receipts.items[idx].error_code.is_none() {
                                    receipts.items[idx].error_code = item
                                        .get("errorCode")
                                        .and_then(|v| v.as_str())
                                        .map(str::to_owned);
                                }
                                changed = true;
                            }
                        }
                    }
                }
            }
            // Locally reconcile `needs_review` media/sticker send steps from their child
            // `media_jobs` row without starting any network I/O.
            for (idx, step) in plan.steps.iter().enumerate() {
                if receipts.items[idx].state == "needs_review"
                    && matches!(
                        step.payload,
                        ForwardStepPayload::Media { .. } | ForwardStepPayload::Sticker { .. }
                    )
                {
                    let job = if let Some(job_id) = receipts.items[idx].media_job_id.as_deref() {
                        self.media_job(account, job_id).ok()
                    } else {
                        self.store
                            .media_job_by_key(account, &format!("send:__fwd:{id}:{idx}"))
                            .ok()
                            .and_then(|row| self.media_job(account, &row.id).ok())
                    };
                    if let Some(job) = job {
                        if receipts.items[idx].media_job_id.is_none() {
                            receipts.items[idx].media_job_id = Some(job.id.clone());
                            receipts.items[idx].projected_externally = true;
                        }
                        match job.state.as_str() {
                            "accepted" | "available" => {
                                receipts.items[idx].state = "accepted".into();
                                if receipts.items[idx].server_id.is_none() {
                                    receipts.items[idx].server_id =
                                        extract_media_job_server_id(&job);
                                }
                                if receipts.items[idx].local_message_id.is_none() {
                                    receipts.items[idx].local_message_id =
                                        extract_media_job_message_id(&job);
                                }
                                receipts.items[idx].projection_terminal =
                                    media_job_projection_settled(&job);
                                receipts.items[idx].error_code = None;
                                changed = true;
                            }
                            "failed" => {
                                receipts.items[idx].state = "failed".into();
                                receipts.items[idx].error_code =
                                    Some(job.reason.unwrap_or_else(|| "service_rejected".into()));
                                changed = true;
                            }
                            "cancelled" => {
                                receipts.items[idx].state = "cancelled".into();
                                receipts.items[idx].error_code = Some("cancelled".into());
                                changed = true;
                            }
                            _ => {}
                        }
                    }
                }
            }
            for (idx, step) in plan.steps.iter().enumerate() {
                if receipts.items[idx].state == "accepted"
                    && receipts.items[idx].local_message_id.is_none()
                    && !receipts.items[idx].projection_terminal
                {
                    if !receipts.items[idx].projected_externally {
                        if let Some(server_id) = receipts.items[idx].server_id.as_deref() {
                            if let Ok(local_id) = self.project_forward_step(
                                account,
                                &id,
                                &plan.request.destination,
                                step,
                                server_id,
                            ) {
                                receipts.items[idx].local_message_id = Some(local_id);
                                receipts.items[idx].projection_terminal = true;
                                changed = true;
                            }
                        }
                    } else if let Some(job_id) = receipts.items[idx].media_job_id.clone() {
                        if let Ok(maybe_id) = self.repair_media_job_projection(account, &job_id) {
                            if let Some(local_id) = maybe_id {
                                receipts.items[idx].local_message_id = Some(local_id);
                                receipts.items[idx].projection_terminal = true;
                                changed = true;
                            } else if let Ok(job) = self.media_job(account, &job_id) {
                                if media_job_projection_settled(&job) {
                                    receipts.items[idx].projection_terminal = true;
                                    changed = true;
                                }
                            }
                        }
                    }
                }
            }
            let all_accepted = !receipts.items.is_empty()
                && receipts.items.iter().all(|item| item.state == "accepted");
            let any_uncertain = receipts.items.iter().any(|item| {
                matches!(
                    item.state.as_str(),
                    "needs_review" | "queued" | "submitting"
                )
            });
            let any_failed = receipts.items.iter().any(|item| item.state == "failed");
            let any_accepted = receipts.items.iter().any(|item| item.state == "accepted");
            let prior_code = record
                .operation
                .result
                .get("code")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            let prior_projection = record
                .operation
                .result
                .get("profileProjection")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            let mut result = build_result(&plan, &receipts, prior_code, None);
            let done = result.profile_projection == "complete";
            let promote_succeeded = (record.phase == "projecting"
                || (record.phase == "needs_review" && all_accepted))
                && done;
            let promote_failed = record.phase == "needs_review"
                && !any_uncertain
                && any_failed
                && (done || !any_accepted);
            let promote_cancelled =
                record.phase == "needs_review" && !any_uncertain && !any_failed && !any_accepted;
            let projection_changed =
                prior_projection.as_deref() != Some(result.profile_projection.as_str());
            if changed
                || promote_succeeded
                || promote_failed
                || promote_cancelled
                || projection_changed
            {
                if changed {
                    let sealed = self.vault.seal(
                        account,
                        &purpose(&id, "receipts"),
                        &serde_json::to_vec(&receipts)?,
                    )?;
                    let _ = self.store.update_forward_receipts(account, &id, &sealed);
                }
                if promote_succeeded {
                    result = build_result(&plan, &receipts, None, None);
                } else if promote_failed {
                    let failed_code = receipts
                        .items
                        .iter()
                        .find(|item| item.state == "failed")
                        .and_then(|item| item.error_code.clone())
                        .or_else(|| Some("service_rejected".into()));
                    result = build_result(&plan, &receipts, failed_code, None);
                } else if promote_cancelled {
                    result = build_result(&plan, &receipts, Some("cancelled".into()), None);
                }
                let mut op = record.operation;
                let next_phase = if promote_succeeded {
                    op.state = "succeeded".into();
                    "succeeded"
                } else if promote_failed {
                    op.state = "failed".into();
                    "failed"
                } else if promote_cancelled {
                    op.state = "cancelled".into();
                    "cancelled"
                } else if record.phase == "projecting" {
                    op.state = "running".into();
                    "projecting"
                } else {
                    record.phase.as_str()
                };
                op.result = serde_json::to_value(&result)?;
                op.updated_at = now();
                if self
                    .store
                    .advance_message_forward(&op, next_phase, record.step)
                    .is_ok()
                {
                    repaired += 1;
                }
            }
        }
        Ok(repaired)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_validation_enforces_mode_title_bounds_and_uniqueness() {
        let valid_separate = MessageForwardRequest {
            destination: "wxid_dest".into(),
            message_ids: vec!["msg_1".into()],
            source_thread_id: Some("wxid_src".into()),
            mode: MessageForwardMode::Separate,
            title: None,
            note: Some("FYI".into()),
        };
        assert!(valid_separate.validate().is_ok());

        // Title is rejected on separate mode.
        let bad_title = MessageForwardRequest {
            title: Some("Custom".into()),
            ..valid_separate.clone()
        };
        assert!(bad_title.validate().is_err());

        // Duplicate message IDs are rejected.
        let dup_ids = MessageForwardRequest {
            message_ids: vec!["msg_1".into(), "msg_1".into()],
            ..valid_separate.clone()
        };
        assert!(dup_ids.validate().is_err());

        // Empty message IDs are rejected.
        let empty = MessageForwardRequest {
            message_ids: vec![],
            ..valid_separate.clone()
        };
        assert!(empty.validate().is_err());

        // Combine mode accepts title override.
        let valid_combine = MessageForwardRequest {
            destination: "wxid_dest".into(),
            message_ids: vec!["msg_1".into(), "msg_2".into()],
            source_thread_id: None,
            mode: MessageForwardMode::Combine,
            title: Some("Project Notes".into()),
            note: Some("See above".into()),
        };
        assert!(valid_combine.validate().is_ok());
    }

    #[test]
    fn echo_matchers_reconcile_location_and_combined_record_normalization() {
        let loc_a = "<msg><location x=\"37.7749\" y=\"-122.4194\" scale=\"15\" label=\"Civic Center\" poiname=\"Hall\"/></msg>";
        let loc_b = "<msg><location poiname=\"Hall\" label=\"Civic Center\" scale=\"15\" y=\"-122.4194\" x=\"37.7749\"/></msg>";
        let loc_c = "<msg><location x=\"37.7750\" y=\"-122.4194\" scale=\"15\" label=\"Civic Center\" poiname=\"Hall\"/></msg>";
        assert!(location_echo_matches("wxid_peer", None, loc_a, None, loc_b));
        assert!(!location_echo_matches(
            "wxid_peer",
            None,
            loc_a,
            None,
            loc_c
        ));

        let record_cdata = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Chat History</title><des>Alice: Hi</des><type>19</type><recorditem><![CDATA[<recordinfo><title>Chat History</title><datalist count=\"1\"><dataitem datatype=\"1\"><sourcename>Alice</sourcename><datadesc>Hi</datadesc></dataitem></datalist></recordinfo>]]></recorditem></appmsg><fromusername>wxid_me</fromusername></msg>";
        let record_escaped = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>Chat History</title><des>Alice: Hi</des><type>19</type><recorditem>&lt;recordinfo&gt;&lt;title&gt;Chat History&lt;/title&gt;&lt;datalist count=&quot;1&quot;&gt;&lt;dataitem datatype=&quot;1&quot;&gt;&lt;sourcename&gt;Alice&lt;/sourcename&gt;&lt;datadesc&gt;Hi&lt;/datadesc&gt;&lt;/dataitem&gt;&lt;/datalist&gt;&lt;/recordinfo&gt;</recorditem></appmsg></msg>";
        assert!(app_msg_echo_matches(
            "wxid_peer",
            None,
            record_cdata,
            None,
            record_escaped
        ));
    }

    #[test]
    fn game_sticker_filter_allows_regular_gameext_zero_and_rejects_games() {
        let regular_zero = r#"<?xml version="1.0"?><msg><emoji md5="0123456789abcdef0123456789abcdef" type="2" len="4096" width="240" height="240"/><gameext type="0" content="0"/></msg>"#;
        let regular_no_gameext =
            r#"<msg><emoji md5="0123456789abcdef0123456789abcdef" type="1" len="2048"/></msg>"#;
        let game_rps = r#"<msg><emoji md5="0123456789abcdef0123456789abcdef" type="2" len="4096"/><gameext type="1" content="2"/></msg>"#;
        let game_dice = r#"<msg><emoji md5="0123456789abcdef0123456789abcdef" type="2" len="4096"/><gameext type="2" content="5"/></msg>"#;
        let game_md5_only =
            r#"<msg><emoji md5="9bd1281af3a31710a45b84d736363691" type="2" len="4096"/></msg>"#;

        assert!(!is_game_sticker(regular_zero));
        assert!(!is_game_sticker(regular_no_gameext));
        assert!(is_game_sticker(game_rps));
        assert!(is_game_sticker(game_dice));
        assert!(is_game_sticker(game_md5_only));
    }

    #[tokio::test]
    async fn wait_media_job_waits_for_accepted_projection_and_repair_recovers_external_jobs() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();

        // Simulate `media.rs:4729`: job enters `accepted` BEFORE `messageIds` and
        // `profileProjection: "complete"` are written by `project_media_send_receipts`.
        let job_id = "media-race-job";
        let (mut row, _) = store
            .create_media_job(
                "one",
                job_id,
                "send:k-race",
                &"a".repeat(64),
                "send",
                &serde_json::json!({
                    "threadId": "wxid_dest",
                    "serverMessageId": "88001",
                    "result": {
                        "nativeReceipt": { "status": "server_accepted" }
                    }
                }),
                b"sealed-placeholder",
            )
            .unwrap();
        row.state = "accepted".into();
        row.phase = "completed".into();
        store.save_media_job("one", &row).unwrap();

        let store_bg = store.clone();
        let updater = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let mut r = store_bg.media_job("one", job_id).unwrap();
            r.data["result"]["profileProjection"] = serde_json::json!("complete");
            r.data["result"]["messageIds"] = serde_json::json!(["msg_projected_1"]);
            store_bg.save_media_job("one", &r).unwrap();
        });

        let cancel = AtomicBool::new(false);
        let settled = core.wait_media_job("one", job_id, &cancel).await.unwrap();
        updater.await.unwrap();
        assert_eq!(settled.state, "accepted");
        assert_eq!(
            extract_media_job_message_id(&settled).as_deref(),
            Some("msg_projected_1")
        );
        assert!(media_job_projection_settled(&settled));

        // Also verify `repair_message_forwards` recovers a forward operation stuck in
        // `projecting` for an externally projected media step once its child media job has
        // populated `messageIds`.
        let op_id = "fwd-repair-media";
        let plan = ForwardPlan {
            request: MessageForwardRequest {
                destination: "wxid_dest".into(),
                message_ids: vec!["msg_src_1".into()],
                source_thread_id: Some("wxid_src".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
            resolved_source_thread: Some("wxid_src".into()),
            own: "wxid_me".into(),
            uin: 1,
            authorization: [0; 32],
            owner: core.ownership_generation.clone(),
            epoch: None,
            steps: vec![ForwardStepPlan {
                index: 0,
                kind: "message".into(),
                source_message_ids: vec!["msg_src_1".into()],
                client_id: "fwd_repair_0".into(),
                payload: ForwardStepPayload::Media {
                    source_message_id: "msg_src_1".into(),
                    kind: MediaKind::Image,
                    filename: Some("photo.jpg".into()),
                },
            }],
        };
        let receipts = ForwardReceipts {
            items: vec![ForwardStepReceipt {
                state: "accepted".into(),
                server_id: Some("88001".into()),
                local_message_id: None,
                error_code: None,
                projected_externally: true,
                media_job_id: Some(job_id.into()),
                projection_terminal: false,
            }],
        };
        let initial_result = build_result(&plan, &receipts, None, None);
        assert_eq!(initial_result.profile_projection, "pending");
        let stamp = now();
        let mut op = Operation {
            id: op_id.into(),
            account_id: "one".into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: serde_json::to_value(&initial_result).unwrap(),
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        let sealed_req = core
            .vault
            .seal(
                "one",
                &purpose(op_id, "request"),
                &serde_json::to_vec(&plan).unwrap(),
            )
            .unwrap();
        let sealed_rec = core
            .vault
            .seal(
                "one",
                &purpose(op_id, "receipts"),
                &serde_json::to_vec(&receipts).unwrap(),
            )
            .unwrap();
        store
            .create_message_forward(&op, "repair-key", &"b".repeat(64), &sealed_req, &sealed_rec)
            .unwrap();
        op.state = "running".into();
        store.advance_message_forward(&op, "projecting", 0).unwrap();

        let repaired = core.repair_message_forwards("one").unwrap();
        assert_eq!(repaired, 1);
        let done = store.operation("one", op_id).unwrap();
        assert_eq!(done.state, "succeeded");
        assert_eq!(done.result["profileProjection"], "complete");
        assert_eq!(done.result["items"][0]["localMessageId"], "msg_projected_1");
    }

    #[test]
    fn pick_forward_assets_skips_thumbnails_and_expired_variants() {
        let mk = |id: &str, variant: MediaVariant, state: &str| crate::MediaAsset {
            id: id.into(),
            account_id: "one".into(),
            message_id: Some("m1".into()),
            kind: MediaKind::Image,
            variant,
            actual_variant: (state == "available").then_some(variant),
            state: state.into(),
            content_type: None,
            byte_length: None,
            advertised_byte_length: None,
            auto_download_allowed: None,
            sha256: None,
            filename: None,
            expires_at: None,
            reason: None,
            retryable: false,
            job_id: None,
            content_url: None,
            animation_frames: None,
            official_writeback: "unsupported".into(),
            preview: None,
        };

        // Cached thumbnail alone is NEVER picked as cached or download candidate.
        let thumb_only = vec![mk("thumb", MediaVariant::Thumbnail, "available")];
        assert!(pick_forward_cached_asset(&thumb_only).is_none());
        assert!(pick_forward_download_candidates(&thumb_only).is_empty());

        // Cached thumbnail + expired original + pending standard -> picks pending standard.
        let mixed = vec![
            mk("thumb", MediaVariant::Thumbnail, "available"),
            mk("orig", MediaVariant::Original, "expired"),
            mk("std", MediaVariant::Standard, "pending"),
        ];
        assert!(pick_forward_cached_asset(&mixed).is_none());
        let candidates = pick_forward_download_candidates(&mixed);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, "std");
        assert_eq!(candidates[0].variant, MediaVariant::Standard);

        // Available original beats pending standard.
        let cached = vec![
            mk("thumb", MediaVariant::Thumbnail, "available"),
            mk("std", MediaVariant::Standard, "pending"),
            mk("orig", MediaVariant::Original, "available"),
        ];
        assert_eq!(pick_forward_cached_asset(&cached).unwrap().id, "orig");
    }

    #[test]
    #[expect(clippy::too_many_lines)]
    fn repair_message_forwards_reconciles_recovery_and_promotes_received_accepted() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();

        // Case 1: 2-step forward where step 0 was accepted (externally projected) and step 1
        // crashed in `submitting`. Startup recovery marks step 1 `needs_review`; local repair
        // must keep step 1 `needs_review` (never reverting it to `queued`) while finishing step 0.
        let job_id = "media-job-partial";
        let (mut row, _) = store
            .create_media_job(
                "one",
                job_id,
                "send:k-partial-repair",
                &"c".repeat(64),
                "send",
                &serde_json::json!({
                    "threadId": "wxid_dest",
                    "serverMessageId": "99001",
                    "result": {
                        "profileProjection": "complete",
                        "messageIds": ["msg_out_step0"]
                    }
                }),
                b"sealed",
            )
            .unwrap();
        row.state = "accepted".into();
        row.phase = "completed".into();
        store.save_media_job("one", &row).unwrap();

        let plan2 = ForwardPlan {
            request: MessageForwardRequest {
                destination: "wxid_dest".into(),
                message_ids: vec!["m0".into(), "m1".into()],
                source_thread_id: Some("wxid_src".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
            resolved_source_thread: Some("wxid_src".into()),
            own: "wxid_me".into(),
            uin: 1,
            authorization: [0; 32],
            owner: core.ownership_generation.clone(),
            epoch: None,
            steps: vec![
                ForwardStepPlan {
                    index: 0,
                    kind: "message".into(),
                    source_message_ids: vec!["m0".into()],
                    client_id: "c0".into(),
                    payload: ForwardStepPayload::Media {
                        source_message_id: "m0".into(),
                        kind: MediaKind::Image,
                        filename: None,
                    },
                },
                ForwardStepPlan {
                    index: 1,
                    kind: "message".into(),
                    source_message_ids: vec!["m1".into()],
                    client_id: "c1".into(),
                    payload: ForwardStepPayload::Text {
                        text: "second".into(),
                        created_at: 1,
                        client_id_num: 2,
                    },
                },
            ],
        };
        let receipts2 = ForwardReceipts {
            items: vec![
                ForwardStepReceipt {
                    state: "accepted".into(),
                    server_id: Some("99001".into()),
                    local_message_id: None,
                    error_code: None,
                    projected_externally: true,
                    media_job_id: Some(job_id.into()),
                    projection_terminal: false,
                },
                ForwardStepReceipt {
                    state: "queued".into(),
                    ..Default::default()
                },
            ],
        };
        let mut op2 = Operation {
            id: "fwd-reconcile".into(),
            account_id: "one".into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: serde_json::to_value(build_result(&plan2, &receipts2, None, None)).unwrap(),
            created_at: now(),
            updated_at: now(),
        };
        let req2 = core
            .vault
            .seal(
                "one",
                &purpose("fwd-reconcile", "request"),
                &serde_json::to_vec(&plan2).unwrap(),
            )
            .unwrap();
        let rec2 = core
            .vault
            .seal(
                "one",
                &purpose("fwd-reconcile", "receipts"),
                &serde_json::to_vec(&receipts2).unwrap(),
            )
            .unwrap();
        store
            .create_message_forward(&op2, "k-reconcile", &"d".repeat(64), &req2, &rec2)
            .unwrap();
        // Simulate step 1 having entered `submitting` and been recovered by `recover_message_forwards`.
        op2.result["items"][1]["state"] = serde_json::json!("needs_review");
        op2.result["items"][1]["errorCode"] = serde_json::json!("operation_interrupted");
        op2.result["code"] = serde_json::json!("operation_interrupted");
        op2.state = "needs_review".into();
        store
            .advance_message_forward(&op2, "needs_review", 1)
            .unwrap();

        assert_eq!(core.repair_message_forwards("one").unwrap(), 1);
        let after2 = store.operation("one", "fwd-reconcile").unwrap();
        assert_eq!(after2.state, "needs_review");
        assert_eq!(after2.result["profileProjection"], "complete");
        assert_eq!(after2.result["items"][0]["localMessageId"], "msg_out_step0");
        assert_eq!(after2.result["items"][1]["state"], "needs_review");
        assert_eq!(
            after2.result["items"][1]["errorCode"],
            "operation_interrupted"
        );

        // Case 2: 1-step forward crashed in `received` after sealing an `accepted` receipt.
        // Recovery marks it `needs_review` with `profileProjection: "pending"`; local repair
        // finishes projection and promotes it to `succeeded` with `code` cleared.
        let plan1 = ForwardPlan {
            steps: vec![plan2.steps[0].clone()],
            ..plan2
        };
        let receipts1 = ForwardReceipts {
            items: vec![ForwardStepReceipt {
                state: "accepted".into(),
                server_id: Some("99001".into()),
                local_message_id: None,
                error_code: None,
                projected_externally: true,
                media_job_id: Some(job_id.into()),
                projection_terminal: false,
            }],
        };
        let mut op1 = Operation {
            id: "fwd-received-crash".into(),
            account_id: "one".into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: serde_json::json!({
                "destination": "wxid_dest",
                "mode": "separate",
                "messageIds": ["m0"],
                "partial": false,
                "remoteOutcome": "unknown",
                "profileProjection": "not_applicable",
                "items": [{ "index": 0, "kind": "message", "sourceMessageIds": ["m0"], "state": "submitting", "clientId": "c0" }]
            }),
            created_at: now(),
            updated_at: now(),
        };
        let req1 = core
            .vault
            .seal(
                "one",
                &purpose("fwd-received-crash", "request"),
                &serde_json::to_vec(&plan1).unwrap(),
            )
            .unwrap();
        let rec1 = core
            .vault
            .seal(
                "one",
                &purpose("fwd-received-crash", "receipts"),
                &serde_json::to_vec(&receipts1).unwrap(),
            )
            .unwrap();
        store
            .create_message_forward(&op1, "k-received-crash", &"e".repeat(64), &req1, &rec1)
            .unwrap();
        op1.state = "needs_review".into();
        op1.result["profileProjection"] = serde_json::json!("pending");
        op1.result["code"] = serde_json::json!("operation_interrupted");
        op1.result["items"][0]["state"] = serde_json::json!("needs_review");
        store
            .advance_message_forward(&op1, "needs_review", 0)
            .unwrap();

        assert_eq!(core.repair_message_forwards("one").unwrap(), 1);
        let after1 = store.operation("one", "fwd-received-crash").unwrap();
        assert_eq!(after1.state, "succeeded");
        assert_eq!(after1.result["profileProjection"], "complete");
        assert_eq!(after1.result["remoteOutcome"], "accepted");
        assert!(after1.result.get("code").is_none());
        assert_eq!(after1.result["items"][0]["state"], "accepted");
        assert_eq!(after1.result["items"][0]["localMessageId"], "msg_out_step0");
    }

    #[test]
    #[expect(clippy::too_many_lines)]
    fn hold_forward_preserves_submitting_uncertainty_and_cancel_allows_queued_later_step() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();

        // Setup account runtime fences so `begin_forward_step` succeeds.
        store
            .put_runtime("one", "account-state", b"state-v1")
            .unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .put_runtime(
                "one",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();
        let state_gen = format!("{:x}", Sha256::digest(b"state-v1"));
        store
            .put_runtime(
                "one",
                "saved-login-accepted-state-generation",
                state_gen.as_bytes(),
            )
            .unwrap();

        let make_plan = |steps: Vec<ForwardStepPlan>| ForwardPlan {
            request: MessageForwardRequest {
                destination: "wxid_dest".into(),
                message_ids: steps
                    .iter()
                    .flat_map(|s| s.source_message_ids.clone())
                    .collect(),
                source_thread_id: Some("wxid_src".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
            resolved_source_thread: Some("wxid_src".into()),
            own: "wxid_me".into(),
            uin: 1,
            authorization: [0; 32],
            owner: core.ownership_generation.clone(),
            epoch: None,
            steps,
        };

        // 1. After `begin_forward_step` moves phase to `submitting` (while sealed receipt is
        // still `queued`), `hold_forward` must mark the in-flight item `needs_review` with
        // `remoteOutcome: "unknown"`, NEVER `cancelled` / `not_attempted`.
        let plan_sub = make_plan(vec![
            ForwardStepPlan {
                index: 0,
                kind: "message".into(),
                source_message_ids: vec!["m0".into()],
                client_id: "c0".into(),
                payload: ForwardStepPayload::Text {
                    text: "hello".into(),
                    created_at: 1,
                    client_id_num: 1,
                },
            },
            ForwardStepPlan {
                index: 1,
                kind: "message".into(),
                source_message_ids: vec!["m1".into()],
                client_id: "c1".into(),
                payload: ForwardStepPayload::Text {
                    text: "world".into(),
                    created_at: 2,
                    client_id_num: 2,
                },
            },
        ]);
        let receipts_sub = ForwardReceipts {
            items: vec![
                ForwardStepReceipt {
                    state: "queued".into(),
                    ..Default::default()
                },
                ForwardStepReceipt {
                    state: "queued".into(),
                    ..Default::default()
                },
            ],
        };
        let op_sub = Operation {
            id: "fwd-sub-hold".into(),
            account_id: "one".into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: serde_json::to_value(build_result(&plan_sub, &receipts_sub, None, None))
                .unwrap(),
            created_at: now(),
            updated_at: now(),
        };
        let req_sub = core
            .vault
            .seal(
                "one",
                &purpose("fwd-sub-hold", "request"),
                &serde_json::to_vec(&plan_sub).unwrap(),
            )
            .unwrap();
        let rec_sub = core
            .vault
            .seal(
                "one",
                &purpose("fwd-sub-hold", "receipts"),
                &serde_json::to_vec(&receipts_sub).unwrap(),
            )
            .unwrap();
        store
            .create_message_forward(&op_sub, "k-sub-hold", &"1".repeat(64), &req_sub, &rec_sub)
            .unwrap();
        assert!(store
            .begin_forward_step(
                "one",
                "fwd-sub-hold",
                0,
                b"state-v1",
                None,
                &core.ownership_generation
            )
            .unwrap());

        let held = core
            .hold_forward("one", "fwd-sub-hold", Some("forward_operation_interrupted"))
            .unwrap();
        assert_eq!(held.state, "needs_review");
        assert_eq!(held.result["remoteOutcome"], "unknown");
        assert_eq!(held.result["items"][0]["state"], "needs_review");
        assert_eq!(held.result["items"][1]["state"], "cancelled");

        // 2. In a 2-step batch at `phase = "queued", step = 1` (step 0 accepted, step 1 not yet
        // submitted), `cancel_message_forward` must signal the cancel flag instead of failing
        // with `operation_cannot_cancel`.
        let mut op_q = Operation {
            id: "fwd-cancel-step1".into(),
            account_id: "one".into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: serde_json::to_value(build_result(&plan_sub, &receipts_sub, None, None))
                .unwrap(),
            created_at: now(),
            updated_at: now(),
        };
        let req_q = core
            .vault
            .seal(
                "one",
                &purpose("fwd-cancel-step1", "request"),
                &serde_json::to_vec(&plan_sub).unwrap(),
            )
            .unwrap();
        let rec_q = core
            .vault
            .seal(
                "one",
                &purpose("fwd-cancel-step1", "receipts"),
                &serde_json::to_vec(&receipts_sub).unwrap(),
            )
            .unwrap();
        store
            .create_message_forward(&op_q, "k-cancel-step1", &"2".repeat(64), &req_q, &rec_q)
            .unwrap();
        op_q.state = "running".into();
        store.advance_message_forward(&op_q, "queued", 1).unwrap();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        core.cancels
            .lock()
            .unwrap()
            .insert("fwd-cancel-step1".into(), cancel_flag.clone());
        core.cancel_message_forward("one", "fwd-cancel-step1")
            .unwrap();
        assert!(cancel_flag.load(Ordering::SeqCst));

        // 3. `repair_message_forwards` locally reconciles a `needs_review` media step once its
        // child `media_jobs` row finishes (`accepted` -> `succeeded`, `failed` -> `failed`)
        // without starting any network I/O.
        let plan_media = make_plan(vec![ForwardStepPlan {
            index: 0,
            kind: "message".into(),
            source_message_ids: vec!["m_vid".into()],
            client_id: "c_vid".into(),
            payload: ForwardStepPayload::Media {
                source_message_id: "m_vid".into(),
                kind: MediaKind::Video,
                filename: Some("clip.mp4".into()),
            },
        }]);
        for (op_id, key, hash_ch, job_id, job_state, expected_state) in [
            (
                "fwd-media-ok",
                "k-media-ok",
                "3",
                "job-media-ok",
                "accepted",
                "succeeded",
            ),
            (
                "fwd-media-fail",
                "k-media-fail",
                "4",
                "job-media-fail",
                "failed",
                "failed",
            ),
        ] {
            let (mut job_row, _) = store
                .create_media_job(
                    "one",
                    job_id,
                    &format!("send:__fwd:{op_id}:0"),
                    &hash_ch.repeat(64),
                    "send",
                    &serde_json::json!({
                        "threadId": "wxid_dest",
                        "serverMessageId": "77701",
                        "result": if job_state == "accepted" {
                            serde_json::json!({
                                "profileProjection": "complete",
                                "messageIds": ["msg_vid_out"]
                            })
                        } else {
                            serde_json::json!({})
                        }
                    }),
                    b"sealed",
                )
                .unwrap();
            job_row.state = job_state.into();
            job_row.phase = "completed".into();
            if job_state == "failed" {
                job_row.error_code = Some("upload_failed".into());
            }
            store.save_media_job("one", &job_row).unwrap();

            let receipts_m = ForwardReceipts {
                items: vec![ForwardStepReceipt {
                    state: "needs_review".into(),
                    server_id: None,
                    local_message_id: None,
                    error_code: Some("submission_outcome_unknown".into()),
                    projected_externally: true,
                    media_job_id: Some(job_id.into()),
                    projection_terminal: false,
                }],
            };
            let mut op_m = Operation {
                id: op_id.into(),
                account_id: "one".into(),
                kind: "message_forward".into(),
                state: "queued".into(),
                result: serde_json::to_value(build_result(
                    &plan_media,
                    &receipts_m,
                    Some("submission_outcome_unknown".into()),
                    None,
                ))
                .unwrap(),
                created_at: now(),
                updated_at: now(),
            };
            let req_m = core
                .vault
                .seal(
                    "one",
                    &purpose(op_id, "request"),
                    &serde_json::to_vec(&plan_media).unwrap(),
                )
                .unwrap();
            let rec_m = core
                .vault
                .seal(
                    "one",
                    &purpose(op_id, "receipts"),
                    &serde_json::to_vec(&receipts_m).unwrap(),
                )
                .unwrap();
            store
                .create_message_forward(&op_m, key, &hash_ch.repeat(64), &req_m, &rec_m)
                .unwrap();
            op_m.state = "needs_review".into();
            store
                .advance_message_forward(&op_m, "needs_review", 0)
                .unwrap();

            assert_eq!(core.repair_message_forwards("one").unwrap(), 1);
            let done = store.operation("one", op_id).unwrap();
            assert_eq!(done.state, expected_state);
            if expected_state == "succeeded" {
                assert_eq!(done.result["items"][0]["state"], "accepted");
                assert_eq!(done.result["items"][0]["localMessageId"], "msg_vid_out");
                assert!(done.result.get("code").is_none());
            } else {
                assert_eq!(done.result["items"][0]["state"], "failed");
                assert_eq!(done.result["code"], "upload_failed");
            }
            // Second pass does not re-select the settled operation.
            assert_eq!(core.repair_message_forwards("one").unwrap(), 0);
        }
    }

    #[tokio::test]
    async fn execute_forward_distinguishes_daemon_shutdown_from_user_cancel() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();

        let plan = ForwardPlan {
            request: MessageForwardRequest {
                destination: "wxid_dest".into(),
                message_ids: vec!["m0".into(), "m1".into()],
                source_thread_id: Some("wxid_src".into()),
                mode: MessageForwardMode::Separate,
                title: None,
                note: None,
            },
            resolved_source_thread: Some("wxid_src".into()),
            own: "wxid_me".into(),
            uin: 1,
            authorization: [0; 32],
            owner: core.ownership_generation.clone(),
            epoch: None,
            steps: vec![
                ForwardStepPlan {
                    index: 0,
                    kind: "message".into(),
                    source_message_ids: vec!["m0".into()],
                    client_id: "c0".into(),
                    payload: ForwardStepPayload::Text {
                        text: "first".into(),
                        created_at: 1,
                        client_id_num: 1,
                    },
                },
                ForwardStepPlan {
                    index: 1,
                    kind: "message".into(),
                    source_message_ids: vec!["m1".into()],
                    client_id: "c1".into(),
                    payload: ForwardStepPayload::Text {
                        text: "second".into(),
                        created_at: 2,
                        client_id_num: 2,
                    },
                },
            ],
        };

        let seed = |op_id: &str, key: &str, ch: &str, receipts: &ForwardReceipts| {
            let op = Operation {
                id: op_id.into(),
                account_id: "one".into(),
                kind: "message_forward".into(),
                state: "queued".into(),
                result: serde_json::to_value(build_result(&plan, receipts, None, None)).unwrap(),
                created_at: now(),
                updated_at: now(),
            };
            let req = core
                .vault
                .seal(
                    "one",
                    &purpose(op_id, "request"),
                    &serde_json::to_vec(&plan).unwrap(),
                )
                .unwrap();
            let rec = core
                .vault
                .seal(
                    "one",
                    &purpose(op_id, "receipts"),
                    &serde_json::to_vec(receipts).unwrap(),
                )
                .unwrap();
            store
                .create_message_forward(&op, key, &ch.repeat(64), &req, &rec)
                .unwrap();
            op
        };

        // 1. User cancel before step 0 settles as `cancelled` with code `cancelled`.
        let queued_all = ForwardReceipts {
            items: vec![
                ForwardStepReceipt {
                    state: "queued".into(),
                    ..Default::default()
                },
                ForwardStepReceipt {
                    state: "queued".into(),
                    ..Default::default()
                },
            ],
        };
        seed("fwd-user-cancel", "k-user-cancel", "a", &queued_all);
        core.execute_forward("one", "fwd-user-cancel", Arc::new(AtomicBool::new(true)))
            .await
            .unwrap();
        let op_cancel = store.operation("one", "fwd-user-cancel").unwrap();
        assert_eq!(op_cancel.state, "cancelled");
        assert_eq!(op_cancel.result["code"], "cancelled");
        assert_eq!(op_cancel.result["items"][0]["state"], "cancelled");

        // 2. Daemon shutdown (`stopping`) before step 0 bails with `forward_operation_interrupted`
        // and `hold_forward` settles as `failed` (distinct from user `cancelled`).
        core.stopping.store(true, Ordering::Release);
        seed("fwd-stop-step0", "k-stop-step0", "b", &queued_all);
        let err0 = core
            .execute_forward("one", "fwd-stop-step0", Arc::new(AtomicBool::new(false)))
            .await
            .unwrap_err();
        assert_eq!(err0.to_string(), "forward_operation_interrupted");
        let op0 = core
            .hold_forward("one", "fwd-stop-step0", Some(&err0.to_string()))
            .unwrap();
        assert_eq!(op0.state, "failed");
        assert_eq!(op0.result["code"], "forward_operation_interrupted");
        assert_eq!(op0.result["items"][0]["state"], "failed");

        // 3. Daemon shutdown (`stopping`) after step 0 accepted bails with
        // `forward_operation_interrupted` and `hold_forward` settles as `needs_review` with
        // step 0 `accepted` and remaining step 1 `cancelled`.
        let step0_accepted = ForwardReceipts {
            items: vec![
                ForwardStepReceipt {
                    state: "accepted".into(),
                    server_id: Some("91001".into()),
                    local_message_id: Some("msg_out_0".into()),
                    error_code: None,
                    projected_externally: false,
                    media_job_id: None,
                    projection_terminal: true,
                },
                ForwardStepReceipt {
                    state: "queued".into(),
                    ..Default::default()
                },
            ],
        };
        let mut op1 = seed("fwd-stop-step1", "k-stop-step1", "c", &step0_accepted);
        op1.state = "running".into();
        store.advance_message_forward(&op1, "queued", 1).unwrap();
        let err1 = core
            .execute_forward("one", "fwd-stop-step1", Arc::new(AtomicBool::new(false)))
            .await
            .unwrap_err();
        assert_eq!(err1.to_string(), "forward_operation_interrupted");
        let held1 = core
            .hold_forward("one", "fwd-stop-step1", Some(&err1.to_string()))
            .unwrap();
        assert_eq!(held1.state, "needs_review");
        assert_eq!(held1.result["code"], "forward_operation_interrupted");
        assert_eq!(held1.result["items"][0]["state"], "accepted");
        assert_eq!(held1.result["items"][1]["state"], "cancelled");
    }
}
