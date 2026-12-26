//! Call-signaling and VoIP exclusion filters shared by unsafe pushes,
//! raw message reads, and unsafe message projections (calls are out of scope).

use wechat_protocol::wire::SyncCommand;

pub(super) const ADD_MSG_COMMAND_ID: i32 = 5;

/// Tag / `<sysmsg type="...">` prefixes excluded as call signaling.
const CALL_SIGNALING_PREFIXES: &[&str] = &["voip", "multitalk"];

/// Exact call-signaling tag / `<sysmsg type="...">` names excluded from
/// all unsafe push, raw-message, and projection surfaces.
const CALL_SIGNALING_EXACT_MARKERS: &[&str] = &["ilinkvoip", "multivoip", "wxvoip"];

fn is_call_signaling_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    CALL_SIGNALING_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
        || CALL_SIGNALING_EXACT_MARKERS.contains(&lower.as_str())
}

/// True when UTF-8 text carries call / VoIP signaling XML that must stay out
/// of unsafe push streams, raw-message reads, and unsafe message projections.
pub(crate) fn is_call_signaling_xml(text: &str) -> bool {
    let stripped = crate::readonly_summaries::strip_xml_prolog(strip_optional_sender_prefix(text))
        .trim_start();
    if let Ok(doc) = roxmltree::Document::parse_with_options(
        stripped,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    ) {
        let root = doc.root_element();
        if root.tag_name().name().eq_ignore_ascii_case("sysmsg")
            && root.attribute("type").is_some_and(is_call_signaling_name)
        {
            return true;
        }
        if doc
            .descendants()
            .any(|node| node.is_element() && is_call_signaling_name(node.tag_name().name()))
        {
            return true;
        }
    }
    let lower = stripped.to_ascii_lowercase();
    if has_malformed_call_sysmsg_header(&lower) {
        return true;
    }
    has_call_signaling_tag_token(&lower)
}

fn has_malformed_call_sysmsg_header(lower: &str) -> bool {
    let mut rest = lower;
    while let Some(idx) = rest.find("<sysmsg") {
        let after = &rest[idx + "<sysmsg".len()..];
        let boundary = after
            .as_bytes()
            .first()
            .is_none_or(|b| b.is_ascii_whitespace() || *b == b'>');
        if boundary {
            // Stop at the next `<` or `>` and advance past `header` so each
            // byte is scanned at most once (linear time on adversarial input).
            let header = after.split(['<', '>']).next().unwrap_or(after);
            if has_call_type_attr(header) {
                return true;
            }
            rest = &after[header.len()..];
        } else {
            rest = after;
        }
    }
    false
}

fn has_call_type_attr(header: &str) -> bool {
    let bytes = header.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = header[pos..].find("type") {
        let idx = pos + rel;
        let after_name = idx + "type".len();
        let before_ok = idx == 0 || bytes[idx - 1].is_ascii_whitespace();
        if !before_ok {
            pos = after_name;
            continue;
        }
        let ws_after_name = header[after_name..]
            .bytes()
            .take_while(|b| b.is_ascii_whitespace())
            .count();
        let eq_idx = after_name + ws_after_name;
        if bytes.get(eq_idx) != Some(&b'=') {
            pos = eq_idx;
            continue;
        }
        let after_eq = eq_idx + 1;
        let ws_after_eq = header[after_eq..]
            .bytes()
            .take_while(|b| b.is_ascii_whitespace())
            .count();
        let quote_idx = after_eq + ws_after_eq;
        let Some(&quote) = bytes.get(quote_idx) else {
            return false;
        };
        if quote != b'"' && quote != b'\'' {
            pos = quote_idx;
            continue;
        }
        let val_start = quote_idx + 1;
        let val_rest = &header[val_start..];
        if let Some(end) = val_rest.find(quote as char) {
            if is_call_signaling_name(&val_rest[..end]) {
                return true;
            }
            pos = val_start + end + 1;
        } else {
            return is_call_signaling_name(val_rest);
        }
    }
    false
}

fn has_call_signaling_tag_token(lower: &str) -> bool {
    for prefix in CALL_SIGNALING_PREFIXES {
        if lower.contains(&format!("<{prefix}")) || lower.contains(&format!("</{prefix}")) {
            return true;
        }
    }
    CALL_SIGNALING_EXACT_MARKERS
        .iter()
        .any(|m| lower.contains(&format!("<{m}")) || lower.contains(&format!("</{m}>")))
}

fn strip_optional_sender_prefix(text: &str) -> &str {
    let limit = text.len().min(515);
    if let Some(idx) = text.as_bytes()[..limit]
        .windows(2)
        .position(|w| w == b":\n")
    {
        if !text[..idx].contains('<') {
            return &text[idx + 2..];
        }
    }
    text
}

pub(crate) fn is_call_signaling_metadata(
    message_type: Option<i64>,
    system_kind: Option<&str>,
) -> bool {
    if message_type == Some(i64::from(crate::call_records::CALL_RECORD_TYPE)) {
        return true;
    }
    system_kind.is_some_and(is_call_signaling_name)
}

/// Inspect an `AddMsg` (command 5) protobuf directly without requiring an
/// account username identity check. Returns `true` (fail-closed) if the
/// payload cannot be decoded as an AddMsg, has message type 50, or carries
/// call/VoIP signaling XML in field 5 (`content`) or field 10 (`msgsource`).
fn is_call_signaling_add_msg_payload(raw: &[u8]) -> bool {
    use wechat_protocol::protobuf as p;

    let Ok(fields) = p::decode(raw) else {
        return true;
    };
    let Ok(raw_type) = p::scalar(&fields, 4) else {
        return true;
    };
    if raw_type as u32 as i32 == crate::call_records::CALL_RECORD_TYPE {
        return true;
    }
    match p::optional_data(&fields, 5) {
        Ok(Some(content_pb)) => {
            let Ok(nested) = p::decode(content_pb) else {
                return true;
            };
            let Ok(content_opt) = p::optional_data(&nested, 1) else {
                return true;
            };
            if let Some(content_bytes) = content_opt {
                if is_call_signaling_xml(&String::from_utf8_lossy(content_bytes)) {
                    return true;
                }
            }
        }
        Ok(None) => {}
        Err(_) => return true,
    }
    match p::optional_data(&fields, 10) {
        Ok(Some(source_bytes)) => {
            if is_call_signaling_xml(&String::from_utf8_lossy(source_bytes)) {
                return true;
            }
        }
        Ok(None) => {}
        Err(_) => return true,
    }
    false
}

pub(super) fn is_call_signaling_sync_command(
    command: &SyncCommand,
    message_type: Option<i64>,
    system_kind: Option<&str>,
) -> bool {
    if is_call_signaling_metadata(message_type, system_kind) {
        return true;
    }
    if command.id == ADD_MSG_COMMAND_ID && is_call_signaling_add_msg_payload(&command.payload) {
        return true;
    }
    if let Ok(text) = std::str::from_utf8(&command.payload) {
        if is_call_signaling_xml(text) {
            return true;
        }
    }
    false
}

pub(super) fn is_call_signaling_raw_bytes(command_id: Option<i64>, raw: &[u8]) -> bool {
    if command_id == Some(i64::from(ADD_MSG_COMMAND_ID)) && is_call_signaling_add_msg_payload(raw) {
        return true;
    }
    std::str::from_utf8(raw).is_ok_and(is_call_signaling_xml)
}
