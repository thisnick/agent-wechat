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

/// The sentence of a system notice stored as XML.
pub(crate) fn stored_notice(content: &str, own: Option<&str>) -> Option<String> {
    crate::payments::stored_notice(content)
        .or_else(|| crate::group_pin_notices::stored_notice(content, own))
        .or_else(|| crate::template_notices::stored_notice(content))
}
