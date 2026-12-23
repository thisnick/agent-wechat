//! The notice in a group's history that someone pinned or unpinned a message.
//!
//! It arrives as a type-10002 `<sysmsg type="mmchatroomtopmsg">`. The official
//! Linux 4.1.13.26 client stores it as a type-10000 row that keeps the XML,
//! and words it on every read from who acted. It never counts as unread.
use crate::quotes::{child, leaf};
use wechat_protocol::wire::AddMessage;

const SYSMSG_TYPE: &str = "mmchatroomtopmsg";
/// The message type of a system notice, which the official client stores.
pub(crate) const STORED_TYPE: i32 = 10000;
const MAX_XML_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
struct PinNotice {
    pinned: bool,
    nickname: String,
    username: String,
}

fn parse(content: &str) -> Option<PinNotice> {
    let xml = crate::readonly_summaries::strip_xml_prolog(content);
    let doc = crate::readonly_summaries::parse_xml_bounded(xml, MAX_XML_BYTES)?;
    let root = doc.root_element();
    if root.tag_name().name() != "sysmsg"
        || root.tag_name().namespace().is_some()
        || root.attribute("type") != Some(SYSMSG_TYPE)
    {
        return None;
    }
    let notice = child(root, SYSMSG_TYPE)?;
    let field = |name| child(notice, name).and_then(leaf);
    // 1 is a pin, 0 is invalid and anything else is an unpin.
    let operation = field("op")?.trim().parse::<i32>().ok()?;
    (operation != 0).then(|| PinNotice {
        pinned: operation == 1,
        nickname: field("nickname").unwrap_or_default(),
        username: field("username").unwrap_or_default(),
    })
}

/// The XML to store for a received pin notice of a group.
pub(crate) fn incoming(message: &AddMessage) -> Option<String> {
    if message.message_type != crate::pats::SYSTEM_CONTROL_TYPE
        || !message.peer.ends_with("@chatroom")
    {
        return None;
    }
    let text = std::str::from_utf8(&message.content).ok()?;
    // An incoming group control can carry the ordinary "sender:\n" envelope.
    let xml = if text.trim_start().starts_with('<') {
        text
    } else {
        text.split_once(":\n")?.1
    };
    parse(xml)?;
    Some(xml.to_owned())
}

/// Whether a message is a pin notice in its stored form.
pub(crate) fn is_stored_notice(message_type: i32, body: &[u8]) -> bool {
    message_type == STORED_TYPE && std::str::from_utf8(body).is_ok_and(|text| parse(text).is_some())
}

/// The sentence of a stored pin notice.
pub(crate) fn stored_notice(content: &str, own: Option<&str>) -> Option<String> {
    if !content.contains(SYSMSG_TYPE) {
        return None;
    }
    let notice = parse(content)?;
    if own.is_some_and(|own| own == notice.username) {
        return Some(
            if notice.pinned {
                "You pinned a message on top"
            } else {
                "You removed a message from top"
            }
            .into(),
        );
    }
    let name = [&notice.nickname, &notice.username]
        .into_iter()
        .find(|name| !name.trim().is_empty())?;
    Some(if notice.pinned {
        format!("\"{name}\" pinned a message to top")
    } else {
        format!("\"{name}\" removed a message from top")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xml(op: &str) -> String {
        format!(
            "<sysmsg type=\"mmchatroomtopmsg\"><mmchatroomtopmsg><op>{op}</op>\
             <nickname><![CDATA[Ada & co]]></nickname><username>ada</username>\
             </mmchatroomtopmsg></sysmsg>"
        )
    }

    #[test]
    fn a_notice_names_who_pinned_or_unpinned() {
        let told = |op, own| stored_notice(&xml(op), own);
        for (op, own, expected) in [
            ("1", Some("bob"), "\"Ada & co\" pinned a message to top"),
            ("2", None, "\"Ada & co\" removed a message from top"),
            ("1", Some("ada"), "You pinned a message on top"),
            ("2", Some("ada"), "You removed a message from top"),
        ] {
            assert_eq!(told(op, own).as_deref(), Some(expected));
        }
        for op in ["0", "", "x"] {
            assert_eq!(told(op, None), None);
        }
        let nameless = xml("1").replace("<![CDATA[Ada & co]]>", "");
        assert_eq!(
            stored_notice(&nameless, None).as_deref(),
            Some("\"ada\" pinned a message to top")
        );
        assert_eq!(
            stored_notice("<sysmsg type=\"paymsg\">mmchatroomtopmsg</sysmsg>", None),
            None
        );
    }
}
