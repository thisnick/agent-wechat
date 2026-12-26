//! System notices that arrive as a type-10002 control and are stored as a
//! type-10000 row that keeps the control's XML: a pinned message
//! (`group_pin_notices`) and a worded template (`template_notices`), such as
//! a renamed group or a new member. The sentence is made on every read.
use wechat_protocol::wire::AddMessage;

/// The message type of a system notice, which the official client stores.
pub(crate) const STORED_TYPE: i32 = 10000;

/// Strip an optional `"sender:\n"` envelope before the opening `<` of a
/// system notice. The official client writes group notices with their
/// `room@chatroom:\n` prefix kept in `message_content`.
pub(crate) fn strip_envelope(content: &str) -> Option<&str> {
    let trimmed = content.trim_start();
    if trimmed.starts_with('<') {
        return Some(trimmed);
    }
    let (sender, xml) = content.split_once(":\n")?;
    let valid_sender =
        !sender.is_empty() && sender.len() <= 512 && !sender.chars().any(char::is_control);
    valid_sender
        .then(|| xml.trim_start())
        .filter(|xml| xml.starts_with('<'))
}

/// The XML of a received system control. In a group it can follow a
/// "sender:\n" envelope, whose sender is a member or the group itself.
pub(crate) fn control_xml(message: &AddMessage) -> Option<&str> {
    if message.message_type != crate::pats::SYSTEM_CONTROL_TYPE {
        return None;
    }
    let text = std::str::from_utf8(&message.content).ok()?;
    let trimmed = text.trim_start();
    if trimmed.starts_with('<') {
        return Some(trimmed);
    }
    if !["@chatroom", "@im.chatroom"]
        .iter()
        .any(|group| message.peer.ends_with(group))
    {
        return None;
    }
    strip_envelope(text)
}

/// Whether `name` is an XML element name (`[A-Za-z_][A-Za-z0-9_:-]*`).
fn is_xml_tag_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':'))
}

/// Whether `lower` (ASCII-lowercased and trimmed) starts with one of WeChat's
/// XML root elements.
fn starts_with_wechat_xml_root(lower: &str) -> bool {
    ["<sysmsg", "<revokemsg", "<msg", "<appmsg"]
        .into_iter()
        .any(|root| {
            lower.strip_prefix(root).is_some_and(|rest| {
                rest.is_empty()
                    || rest.starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/'))
            })
        })
}

/// Whether `lower` (ASCII-lowercased and trimmed) is wrapped in a single XML
/// element (`<tag ...>...</tag>` or `<tag .../>`).
fn is_xml_envelope(lower: &str) -> bool {
    let Some(after) = lower.strip_prefix('<') else {
        return false;
    };
    let Some(gt) = after.find('>') else {
        return false;
    };
    let head = &after[..gt];
    let name_end = head
        .find(|c: char| c.is_ascii_whitespace() || c == '/')
        .unwrap_or(head.len());
    let name = &head[..name_end];
    if !is_xml_tag_name(name) {
        return false;
    }
    if gt + 1 == after.len() && head.trim_end().ends_with('/') {
        return true;
    }
    lower
        .strip_suffix('>')
        .and_then(|s| s.strip_suffix(name))
        .is_some_and(|s| s.ends_with("</"))
}

/// Whether `text` contains WeChat inline HTML/XML link or media tags (`<a ...>`,
/// `</a>`, `<img .../>`, `<link ...>`, `</link>`). User-typed angle brackets
/// such as `Sprint -> Q2`, `Book <club>`, or `<Ada>` return `false`.
fn contains_wechat_inline_tag(text: &str) -> bool {
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        if let Some(gt) = after.find('>') {
            let inside = &after[..gt];
            if let Some(closing) = inside.strip_prefix('/') {
                let name = closing.trim().to_ascii_lowercase();
                if matches!(name.as_str(), "a" | "link" | "img") {
                    return true;
                }
            } else {
                let name_end = inside
                    .find(|c: char| c.is_ascii_whitespace() || c == '/')
                    .unwrap_or(inside.len());
                let name = inside[..name_end].to_ascii_lowercase();
                let tail = inside[name_end..].trim();
                let self_closing = tail.ends_with('/');
                let has_attribute = tail.contains('=');
                if matches!(name.as_str(), "a" | "link" | "img") && (self_closing || has_attribute)
                {
                    return true;
                }
            }
        }
        rest = after;
    }
    false
}

/// Whether `text` looks like raw XML or WeChat inline link markup rather than
/// readable plain notice text. Allows user-typed angle brackets such as
/// `Sprint -> Q2`, `Book <club>`, and `<Ada>`.
pub(crate) fn is_raw_markup(text: &str) -> bool {
    if text.contains("_wc_custom_link_") || text.contains("]]>") {
        return true;
    }
    let body = strip_envelope(text).unwrap_or(text).trim();
    let lower = body.to_ascii_lowercase();
    if lower.contains("<?xml")
        || lower.contains("<!doctype")
        || lower.contains("<![cdata[")
        || lower.contains("<!--")
    {
        return true;
    }
    starts_with_wechat_xml_root(&lower)
        || is_xml_envelope(&lower)
        || contains_wechat_inline_tag(body)
}

/// The sentence of a system notice stored as XML or with links in its text.
pub(crate) fn stored_notice(content: &str, own: Option<&str>) -> Option<String> {
    crate::payments::stored_notice(content)
        .or_else(|| crate::group_pin_notices::stored_notice(content, own))
        .or_else(|| crate::template_notices::stored_notice(content))
        .or_else(|| linked_notice(content))
}

/// The text of a plain notice with web links, such as "Your account has been
/// restricted ... Tap <a href="https://...">Learn More</a>." A link into the
/// app, such as the one to edit a recalled message, does nothing here, and
/// any other tag means the content isn't a sentence.
fn linked_notice(content: &str) -> Option<String> {
    let mut tags = content.split('<').skip(1).peekable();
    tags.peek()?;
    let only_links = tags.all(|tag| {
        let tag = tag.to_ascii_lowercase();
        tag.starts_with("/a>")
            || ["a href=\"https://", "a href=\"http://"]
                .iter()
                .any(|link| tag.starts_with(link))
    });
    only_links
        .then(|| crate::payments::notice_text(content))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::stored_notice;

    #[test]
    fn a_plain_notice_with_a_link_keeps_its_text() {
        // The wording WeChat sends to an account restricted in a group; the
        // link is shortened.
        let restricted = "Your account has been restricted from chatting in this group. \
            Tap <a href=\"https://security.wechat.com/security/acct/x?t=unban/index&scene_type=0\">\
            Learn More</a>.";
        assert_eq!(
            stored_notice(restricted, None).as_deref(),
            Some("Your account has been restricted from chatting in this group. Tap Learn More.")
        );
        for other in [
            "no link",
            "You recalled a message <a href=\"weixin://revoke_edit\">Edit</a>",
            "<sysmsg type=\"x\"><a href=\"https://y\">z</a></sysmsg>",
            "text <img src=\"x\"/> <a href=\"https://y\">z</a>",
            "text <a href=\"https://y\"",
            "<a href=\"https://y\"></a>",
        ] {
            assert_eq!(stored_notice(other, None), None, "{other}");
        }
    }
}
